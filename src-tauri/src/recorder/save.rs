//! Joining buffered segments into a clip without re-encoding video, re-mixing a saved clip,
//! and the restart backoff.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use super::buffer::{overlapping, select_tail, Segment};
use super::child;
use super::command::{join_args, remix_args, thumbnail_args};
use super::folder::{audio_segments, video_segments};
use super::SavedClip;
use crate::error::{AppError, Result};
use crate::library::names::{clip_file_stem, recorder_temp_name, sanitize_file_name, unique_path};
use crate::loudness;
use crate::types::{ClipLoudness, ClipTrack};

/// How long a save waits for the segment being written to close.
const GROW_TIMEOUT: Duration = Duration::from_millis(2500);
const GROW_POLL: Duration = Duration::from_millis(100);
/// Footage of a stopped recorder older than this (by the newest video segment's last write)
/// is not saved: segments are 1 s long and a save waits up to 2.5 s for the next one, so a
/// working recording is never this far behind.
pub(crate) const STALE_AFTER: Duration = Duration::from_secs(10);
/// What a save says when the capture is interrupted (see [`Halt::Interrupted`]) and the
/// footage it still has is older than [`STALE_AFTER`].
pub(crate) const INTERRUPTED_SAVE_MESSAGE: &str =
    "Capture is interrupted right now — nothing new to save. Overworld keeps trying.";

/// Why a recording records nothing new at the moment of a save.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Halt<'a> {
    /// The session failed (its `Failed` reason).
    Stopped(&'a str),
    /// The session runs, but its capture keeps ending or failing (the desktop cannot be
    /// duplicated, the window closed) and nothing has been recorded since; it keeps trying.
    Interrupted,
}
/// Upper bound for one join, remix or thumbnail run.
const RUN_TIMEOUT: Duration = Duration::from_secs(120);

/// Delay before restart number `attempt` (0-based): 1 s, 2 s, 4 s, then `None` (give up).
pub fn next_backoff(attempt: u32) -> Option<Duration> {
    (attempt < 3).then(|| Duration::from_secs(1 << attempt))
}

fn existing(segments: Vec<Segment>) -> Vec<Segment> {
    segments.into_iter().filter(|s| s.file.is_file()).collect()
}

/// What a clip is made of.
#[derive(Debug, PartialEq)]
pub(crate) struct JoinPlan {
    pub video: Vec<Segment>,
    pub audio: Vec<Segment>,
    /// From the first video segment's start to the last one's end.
    pub duration_ms: i64,
}

/// The last `seconds` of video and the audio overlapping it. Errors when there is no
/// video segment at all (nothing to save yet).
pub(crate) fn plan_join(video: &[Segment], audio: &[Segment], seconds: u32) -> Result<JoinPlan> {
    let tail = select_tail(video, seconds);
    let (Some(first), Some(last)) = (tail.first(), tail.last()) else {
        return Err(AppError::InvalidInput(
            "nothing to save yet: no video has been recorded".into(),
        ));
    };
    let (v0, v1) = (first.start, last.end);
    Ok(JoinPlan {
        video: tail.to_vec(),
        audio: overlapping(audio, v0, v1).to_vec(),
        duration_ms: ((v1 - v0) * 1000.0).round() as i64,
    })
}

// ---- saving ----

/// Everything a save needs, copied out of the recorder so no lock is held while saving.
pub(crate) struct SaveRequest<'a> {
    pub ffmpeg: &'a Path,
    pub buffer: &'a Path,
    /// Slot labels of the audio being recorded; empty when recording video only.
    pub labels: &'a [String],
    pub game_name: &'a str,
    pub clips_dir: Option<&'a Path>,
    pub clip_seconds: u32,
    /// Where the thumbnail goes; `None`: no thumbnail (the caller makes it later).
    pub thumbs_dir: Option<&'a Path>,
    /// Why the recording records nothing new now; `None` while it records.
    pub stopped: Option<Halt<'a>>,
    #[cfg(test)]
    pub gate: Option<std::sync::Arc<SaveGate>>,
}

/// Test hook passed by every gated save once it has chosen its segments (before joining):
/// it waits until `parties` saves have arrived and, for a holding gate, until the test
/// releases it. Every wait gives up after [`GATE_TIMEOUT`] (recorded, so a test can fail
/// instead of hanging).
#[cfg(test)]
pub(crate) struct SaveGate {
    parties: u32,
    needs_release: bool,
    state: Mutex<GateState>,
    changed: std::sync::Condvar,
}

#[cfg(test)]
#[derive(Default)]
struct GateState {
    arrived: u32,
    released: bool,
    timed_out: bool,
}

#[cfg(test)]
pub(crate) const GATE_TIMEOUT: Duration = Duration::from_secs(10);

#[cfg(test)]
impl SaveGate {
    /// Holds one save until [`SaveGate::release`].
    pub(crate) fn hold() -> SaveGate {
        SaveGate::with(1, true)
    }

    /// Lets saves through only once `parties` of them are in progress at the same moment.
    pub(crate) fn rendezvous(parties: u32) -> SaveGate {
        SaveGate::with(parties, false)
    }

    fn with(parties: u32, needs_release: bool) -> SaveGate {
        SaveGate {
            parties,
            needs_release,
            state: Mutex::new(GateState::default()),
            changed: std::sync::Condvar::new(),
        }
    }

    fn pass(&self) {
        let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
        state.arrived += 1;
        self.changed.notify_all();
        let (mut state, wait) = self
            .changed
            .wait_timeout_while(state, GATE_TIMEOUT, |s| {
                s.arrived < self.parties || (self.needs_release && !s.released)
            })
            .unwrap_or_else(|p| p.into_inner());
        if wait.timed_out() {
            state.timed_out = true;
        }
    }

    /// Waits up to `timeout` for `n` saves to have arrived.
    pub(crate) fn wait_arrived(&self, n: u32, timeout: Duration) -> bool {
        let state = self.state.lock().unwrap_or_else(|p| p.into_inner());
        let (state, _) = self
            .changed
            .wait_timeout_while(state, timeout, |s| s.arrived < n)
            .unwrap_or_else(|p| p.into_inner());
        state.arrived >= n
    }

    pub(crate) fn release(&self) {
        let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
        state.released = true;
        self.changed.notify_all();
    }

    /// Whether a save gave up waiting (the rendezvous or release never happened).
    pub(crate) fn timed_out(&self) -> bool {
        self.state
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .timed_out
    }
}

/// Serialises choosing a free clip name and renaming onto it, so two saves in the same
/// second never pick the same name.
pub(crate) static NAME_LOCK: Mutex<()> = Mutex::new(());
static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// A unique temporary file name for this process (see [`recorder_temp_name`]).
fn temp_name(kind: &str) -> String {
    let n = TEMP_COUNTER.fetch_add(1, Ordering::SeqCst);
    recorder_temp_name(kind, std::process::id(), n)
}

/// Removes the temporary file unless it was renamed.
struct TempFile(Option<PathBuf>);

impl Drop for TempFile {
    fn drop(&mut self) {
        if let Some(path) = self.0.take() {
            let _ = std::fs::remove_file(path);
        }
    }
}

/// When the steps of one save ended, for the save's log line.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SaveTimes {
    /// The segments were chosen (after the wait for the segment being written).
    pub segments: Option<Instant>,
    /// The clip file was joined and renamed into place.
    pub joined: Option<Instant>,
    /// The thumbnail was made (or failed).
    pub thumbnail: Option<Instant>,
}

pub(crate) fn save(req: &SaveRequest) -> Result<SavedClip> {
    let mut times = SaveTimes::default();
    // A stopped recording writes no new segment to wait for.
    if req.stopped.is_none() {
        wait_for_next_segment(req.buffer);
    }
    times.segments = Some(Instant::now());
    let video = existing(video_segments(req.buffer));
    check_fresh(req.stopped, newest_segment_age(&video))?;
    let audio = if req.labels.is_empty() {
        Vec::new()
    } else {
        existing(audio_segments(req.buffer))
    };
    let plan = plan_join(&video, &audio, req.clip_seconds);
    #[cfg(test)]
    if let Some(gate) = &req.gate {
        gate.pass();
    }
    let plan = plan?;

    let clips_dir = req
        .clips_dir
        .ok_or_else(|| AppError::ClipsDirUnavailable(PathBuf::new()))?;
    let folder = clips_dir.join(sanitize_file_name(req.game_name));
    std::fs::create_dir_all(&folder).map_err(|_| AppError::ClipsDirUnavailable(folder.clone()))?;
    let mut temp = TempFile(Some(folder.join(temp_name("clip"))));
    let temp_path = temp.0.clone().unwrap_or_default();
    // Fails early (with the right error) if the folder cannot be written.
    std::fs::File::create(&temp_path).map_err(|_| AppError::ClipsDirUnavailable(folder.clone()))?;

    let labels = if plan.audio.is_empty() {
        &[][..]
    } else {
        req.labels
    };
    let mix: Vec<u32> = (1..=labels.len() as u32).collect();
    let args = join_args(&plan.video, &plan.audio, &temp_path, labels, &mix);
    let out = child::run(req.ffmpeg, &args, Some(req.buffer), RUN_TIMEOUT)?;
    if !out.status.success() {
        return Err(join_error(&folder, &temp_path, req.buffer, &out.stderr));
    }

    let path = {
        let _names = NAME_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let stem = clip_file_stem(req.game_name, chrono::Local::now().naive_local());
        let path = unique_path(&folder, &stem, "mp4", |p| p.exists());
        std::fs::rename(&temp_path, &path)
            .map_err(|_| AppError::ClipsDirUnavailable(folder.clone()))?;
        path
    };
    temp.0 = None;
    times.joined = Some(Instant::now());

    let size_bytes = std::fs::metadata(&path).map_or(0, |m| m.len() as i64);
    let thumbnail = req.thumbs_dir.and_then(|dir| {
        let made = thumbnail(req.ffmpeg, &path, dir, plan.duration_ms);
        times.thumbnail = Some(Instant::now());
        made
    });
    Ok(SavedClip {
        thumbnail,
        times,
        path,
        duration_ms: plan.duration_ms,
        size_bytes,
        created_at: chrono::Utc::now().timestamp(),
        tracks: labels
            .iter()
            .enumerate()
            .map(|(i, label)| ClipTrack {
                index: i as u32 + 1,
                label: label.clone(),
                in_mix: true,
            })
            .collect(),
    })
}

/// Refuses to present old footage as a new clip: only when the recording has `stopped`
/// (failed) and its newest video segment was last written more than [`STALE_AFTER`] ago
/// (or there is none). A running recording always saves, also when its picture is old: a
/// static or minimised window writes no new segments in window-capture mode.
pub(crate) fn check_fresh(stopped: Option<Halt>, newest_age: Option<Duration>) -> Result<()> {
    let Some(halt) = stopped.filter(|_| newest_age.is_none_or(|age| age > STALE_AFTER)) else {
        return Ok(());
    };
    Err(AppError::RecordingOff(match halt {
        Halt::Stopped(reason) => format!("Recording has stopped — nothing new to save: {reason}"),
        Halt::Interrupted => INTERRUPTED_SAVE_MESSAGE.to_string(),
    }))
}

/// How long ago the last of `segments` (in order) was last written; `None` if there is
/// none or its time cannot be read.
pub(crate) fn newest_segment_age(segments: &[Segment]) -> Option<Duration> {
    let modified = std::fs::metadata(&segments.last()?.file).ok()?.modified().ok()?;
    Some(modified.elapsed().unwrap_or(Duration::ZERO))
}

/// Waits until the video list has more segments than now (the segment being written has
/// closed), or [`GROW_TIMEOUT`]; a static or minimised window writes none.
fn wait_for_next_segment(buffer: &Path) {
    let before = video_segments(buffer).len();
    let deadline = Instant::now() + GROW_TIMEOUT;
    while Instant::now() < deadline {
        std::thread::sleep(GROW_POLL);
        if video_segments(buffer).len() > before {
            return;
        }
    }
}

/// A failed join is the clips folder's fault only when it concerns the output: the folder
/// is gone, the disk is full, or ffmpeg could not open or write the temporary file. Anything
/// else (typically a buffer segment that could not be read) is an ffmpeg error naming the
/// buffer, so the user is not told the clips folder is unavailable when it is not.
fn join_error(folder: &Path, temp: &Path, buffer: &Path, stderr: &str) -> AppError {
    let temp_name = temp
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let about_output = |line: &str| {
        line.contains("Error opening output")
            || line.contains("No space left on device")
            || (!temp_name.is_empty() && line.contains(&temp_name))
    };
    if !folder.is_dir() || stderr.lines().any(about_output) {
        AppError::ClipsDirUnavailable(folder.to_path_buf())
    } else {
        AppError::Ffmpeg(format!(
            "could not join the clip from the recording buffer {}: {}",
            buffer.display(),
            last_lines(stderr)
        ))
    }
}

/// How many trailing stderr lines an ffmpeg error keeps.
const ERROR_LINES: usize = 5;

fn last_lines(text: &str) -> String {
    crate::applog::last_lines(text, ERROR_LINES)
}

/// `<thumbs_dir>\<clip stem>.jpg` (made unique); `None` if it cannot be made.
pub fn thumbnail(ffmpeg: &Path, clip: &Path, thumbs_dir: &Path, duration_ms: i64) -> Option<PathBuf> {
    std::fs::create_dir_all(thumbs_dir).ok()?;
    let stem = clip.file_stem()?.to_str()?;
    let jpg = unique_path(thumbs_dir, stem, "jpg", |p| p.exists());
    let out = child::run(
        ffmpeg,
        &thumbnail_args(clip, &jpg, duration_ms),
        None,
        RUN_TIMEOUT,
    )
    .ok()?;
    (out.status.success() && jpg.is_file()).then_some(jpg)
}

/// Rebuilds the clip's mix track from the 1-based source tracks in `mix` (`labels` gives
/// their count), writing a temporary file beside the clip and then replacing the clip (the
/// quick trim's crash-safe replace). With `normalise` the new mix is measured first and
/// written at the loudness target in the same run (see `loudness`); its loudness is returned.
pub fn remix_clip(
    ffmpeg: &Path,
    clip: &Path,
    labels: &[String],
    mix: &[u32],
    normalise: bool,
) -> Result<Option<ClipLoudness>> {
    let folder = clip.parent().unwrap_or(Path::new("."));
    let mut temp = TempFile(Some(folder.join(temp_name("remix"))));
    let temp_path = temp.0.clone().unwrap_or_default();
    let loudness = if normalise {
        let tools = loudness::FfmpegTools { ffmpeg, background: false };
        let probed = loudness::Tools::probe(&tools, clip)?;
        let source = loudness::MixSource::Tracks { count: labels.len(), mix: mix.to_vec() };
        let never = std::sync::atomic::AtomicBool::new(false);
        let begun = std::time::Instant::now();
        let done = loudness::transform(&tools, clip, &probed, &temp_path, &source, true, &never, &mut |_| {})?;
        // The path names the game: the line names only what was done.
        crate::applog::info(&loudness::finished_line("a clip's new mix (audio track switches)", &done, begun.elapsed()));
        Some(done.loudness())
    } else {
        let out = child::run(ffmpeg, &remix_args(clip, &temp_path, labels, mix), None, RUN_TIMEOUT)?;
        if !out.status.success() {
            return Err(AppError::Ffmpeg(format!(
                "re-mixing the clip failed: {}",
                last_lines(&out.stderr)
            )));
        }
        None
    };
    crate::trim::replace_file(&temp_path, clip)?;
    temp.0 = None;
    Ok(loudness)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seg(file: &str, start: f64, end: f64) -> Segment {
        Segment {
            file: PathBuf::from(file),
            start,
            end,
        }
    }

    #[test]
    fn backoff_is_one_two_four_seconds_then_gives_up() {
        assert_eq!(next_backoff(0), Some(Duration::from_secs(1)));
        assert_eq!(next_backoff(1), Some(Duration::from_secs(2)));
        assert_eq!(next_backoff(2), Some(Duration::from_secs(4)));
        assert_eq!(next_backoff(3), None);
        assert_eq!(next_backoff(u32::MAX), None);
    }

    #[test]
    fn plan_without_video_is_a_clear_error() {
        let audio = vec![seg("a_000001.ts", 0.0, 1.0)];
        let err = plan_join(&[], &audio, 30).unwrap_err();
        assert!(
            matches!(err, AppError::InvalidInput(ref m) if m.contains("no video")),
            "{err}"
        );
    }

    #[test]
    fn plan_takes_the_tail_and_overlapping_audio() {
        let video: Vec<Segment> = (0..10)
            .map(|i| seg(&format!("v_{i:06}.ts"), 10.5 + i as f64, 11.5 + i as f64))
            .collect();
        let audio: Vec<Segment> = (0..12)
            .map(|i| seg(&format!("a_{i:06}.ts"), 10.0 + i as f64, 11.0 + i as f64))
            .collect();
        let plan = plan_join(&video, &audio, 3).unwrap();
        assert_eq!(plan.video.len(), 3);
        assert_eq!(plan.video[0].start, 17.5);
        assert_eq!(plan.duration_ms, 3000);
        // 17.5..20.5 overlaps a_7 (17..18) through a_10 (20..21).
        let names: Vec<_> = plan
            .audio
            .iter()
            .map(|s| s.file.to_str().unwrap())
            .collect();
        assert_eq!(
            names,
            ["a_000007.ts", "a_000008.ts", "a_000009.ts", "a_000010.ts"]
        );
    }

    #[test]
    fn join_errors_name_the_buffer_when_reading_it_fails() {
        let dir = tempfile::tempdir().unwrap();
        let (folder, buffer) = (dir.path(), Path::new(r"C:\buf\session-1-1\100"));
        let temp = folder.join(".overworld-clip-1-1.tmp.mp4");
        let input = "[concat @ 000] Error opening input v_000003.ts: Permission denied\n\
                     Error opening input file concat:v_000003.ts|v_000004.ts.";
        match join_error(folder, &temp, buffer, input) {
            AppError::Ffmpeg(message) => {
                assert!(message.contains(r"C:\buf\session-1-1\100"), "{message}")
            }
            other => panic!("reading the buffer blamed on the clips folder: {other:?}"),
        }
        let output = format!(
            "[out#0/mp4 @ 000] Error opening output {}: Permission denied",
            temp.display()
        );
        assert!(matches!(
            join_error(folder, &temp, buffer, &output),
            AppError::ClipsDirUnavailable(_)
        ));
        let full = "[mp4 @ 000] Error writing trailer: No space left on device";
        assert!(matches!(
            join_error(folder, &temp, buffer, full),
            AppError::ClipsDirUnavailable(_)
        ));
    }

    #[test]
    fn plan_keeps_a_straddling_audio_segment_and_bounds_across_a_gap() {
        // Video paused between 13 and 20 (Monitor mode in the background).
        let video = vec![
            seg("v_000001.ts", 11.0, 12.0),
            seg("v_000002.ts", 12.0, 13.0),
            seg("v_000003.ts", 20.0, 21.0),
        ];
        let audio: Vec<Segment> = (0..12)
            .map(|i| seg(&format!("a_{i:06}.ts"), 10.4 + i as f64, 11.4 + i as f64))
            .collect();
        let plan = plan_join(&video, &audio, 2).unwrap();
        assert_eq!(plan.video.len(), 2);
        assert_eq!(
            plan.duration_ms, 9000,
            "bounds run from the first start to the last end"
        );
        assert_eq!(
            plan.audio.first().unwrap().file,
            PathBuf::from("a_000001.ts")
        );
        assert_eq!(
            plan.audio.last().unwrap().file,
            PathBuf::from("a_000010.ts")
        );
    }

    #[test]
    fn join_errors_blame_the_folder_only_for_write_problems() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path();
        let temp = folder.join("t.tmp.mp4");
        let buffer = Path::new(r"C:\buf");
        assert!(matches!(
            join_error(
                folder,
                &temp,
                buffer,
                "[out] Error opening output x.mp4: No space left on device"
            ),
            AppError::ClipsDirUnavailable(_)
        ));
        assert!(matches!(
            join_error(&folder.join("gone"), &temp, buffer, "whatever"),
            AppError::ClipsDirUnavailable(_)
        ));
        assert!(matches!(
            join_error(folder, &temp, buffer, "concat: v_1.ts: No such file"),
            AppError::Ffmpeg(_)
        ));
    }

    #[test]
    fn a_stopped_recorder_refuses_only_old_footage() {
        let reason = "video capture keeps failing (exit code 1)";
        let fresh = Some(Duration::from_secs(2));
        let old = Some(STALE_AFTER + Duration::from_secs(1));
        // Running normally: always saved, even an old picture (a static or minimised window
        // writes no segments in window-capture mode).
        assert!(check_fresh(None, old).is_ok());
        assert!(check_fresh(None, None).is_ok());
        // Stopped: recent footage is still saved, old footage is refused with the reason.
        assert!(check_fresh(Some(Halt::Stopped(reason)), fresh).is_ok());
        for age in [old, None] {
            match check_fresh(Some(Halt::Stopped(reason)), age) {
                Err(AppError::RecordingOff(message)) => assert_eq!(
                    message,
                    format!("Recording has stopped — nothing new to save: {reason}")
                ),
                other => panic!("old footage of a stopped recorder saved: {other:?}"),
            }
        }
    }

    #[test]
    fn an_interrupted_capture_saves_what_it_recorded_until_that_is_old() {
        // Down for a moment: the footage up to the outage is still new enough.
        assert!(check_fresh(Some(Halt::Interrupted), Some(Duration::from_secs(4))).is_ok());
        for age in [Some(STALE_AFTER + Duration::from_secs(1)), None] {
            match check_fresh(Some(Halt::Interrupted), age) {
                Err(AppError::RecordingOff(message)) => assert_eq!(message, INTERRUPTED_SAVE_MESSAGE),
                other => panic!("old footage of an interrupted capture saved: {other:?}"),
            }
        }
        assert!(!INTERRUPTED_SAVE_MESSAGE.contains("ffmpeg"));
    }

    #[test]
    fn newest_segment_age_reads_the_last_existing_segment() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("v_000002.ts");
        std::fs::write(&file, b"x").unwrap();
        let segments = vec![
            Segment {
                file: dir.path().join("v_000001.ts"),
                start: 0.0,
                end: 1.0,
            },
            Segment {
                file,
                start: 1.0,
                end: 2.0,
            },
        ];
        let age = newest_segment_age(&segments).unwrap();
        assert!(age < Duration::from_secs(5), "{age:?}");
        assert_eq!(newest_segment_age(&[]), None);
    }

    /// Runs the bundled ffmpeg in `dir` and fails with its error output.
    fn run_in(dir: &Path, args: &[String]) {
        let out = std::process::Command::new(super::child::ffmpeg_exe())
            .args(args)
            .current_dir(dir)
            .output()
            .unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    }

    /// The recorder's 1 s segment arguments, writing `list` and `pattern` in `dir`.
    fn segments_into(list: &str, pattern: &str) -> Vec<String> {
        [
            "-f", "segment", "-segment_time", "1", "-segment_format", "mpegts",
            "-segment_format_options", "mpegts_copyts=1", "-segment_list_type", "csv",
            "-segment_list", list, "-segment_start_number", "1", "-reset_timestamps", "0", pattern,
        ]
        .map(String::from)
        .to_vec()
    }

    /// Where the time of a save goes on a large recording: 31 s of 3440x1440 at 60 fps from
    /// NVENC at the Medium preset's bitrate (busy content, so the bitrate is reached) and two
    /// audio tracks, saved as a 30 s clip. The wait for the segment being written is not
    /// part of this (the recording is "stopped"); it is 0 to 1 s plus up to one 100 ms poll.
    #[test]
    #[ignore = "benchmark: encodes 31 s of 3440x1440 video with NVENC, then saves it; run with --ignored --nocapture"]
    fn bench_save_steps_on_a_large_recording() {
        use crate::recorder::command::{bitrate_kbps, codec_args, quality_level};
        use crate::types::{BitratePreset, VideoEncoder};
        let root = tempfile::tempdir().unwrap();
        let buffer = root.path().join("buffer");
        std::fs::create_dir_all(&buffer).unwrap();
        let (w, h, fps, secs) = (3440, 1440, 60, 31);
        let rate = bitrate_kbps(BitratePreset::Medium, w, h, fps).min(super::super::command::MAX_BITRATE_KBPS);
        let source = format!("testsrc2=size={w}x{h}:rate={fps},noise=alls=24:allf=t");
        let mut video: Vec<String> = ["-hide_banner", "-v", "error", "-f", "lavfi", "-i", &source, "-t", &secs.to_string()]
            .map(String::from)
            .to_vec();
        video.extend(["-map", "0:v:0", "-pix_fmt", "nv12"].map(String::from));
        video.extend(codec_args(&VideoEncoder::Nvenc, fps, rate, quality_level(BitratePreset::Medium), crate::encoder::RateControl::Constant));
        video.extend(["-force_key_frames", "expr:gte(t,n_forced*1)", "-copyts"].map(String::from));
        video.extend(segments_into("video-1.csv", "v_%06d.ts"));
        let begun = Instant::now();
        run_in(&buffer, &video);
        let mut audio: Vec<String> = [
            "-hide_banner", "-v", "error", "-f", "lavfi", "-i", "sine=f=440:sample_rate=48000", "-f", "lavfi", "-i",
            "sine=f=880:sample_rate=48000", "-t",
        ]
        .map(String::from)
        .to_vec();
        audio.push(secs.to_string());
        audio.extend(["-map", "0:a", "-map", "1:a", "-c:a", "aac", "-b:a", "160k", "-copyts"].map(String::from));
        audio.extend(segments_into(AUDIO_LIST_NAME, "a_%06d.ts"));
        run_in(&buffer, &audio);
        println!("buffer made in {:?} ({rate} kbit/s)", begun.elapsed());

        let labels = vec!["Game".to_string(), "Microphone".to_string()];
        let clips = root.path().join("clips");
        let thumbs = root.path().join("thumbs");
        let ffmpeg = super::child::ffmpeg_exe();
        for round in 1..=3 {
            let started = Instant::now();
            let saved = save(&SaveRequest {
                ffmpeg: &ffmpeg,
                buffer: &buffer,
                labels: &labels,
                game_name: "Bench",
                clips_dir: Some(&clips),
                clip_seconds: 30,
                thumbs_dir: Some(&thumbs),
                stopped: Some(Halt::Stopped("bench")),
                gate: None,
            })
            .unwrap();
            let ms = |at: Option<Instant>| at.map_or(-1, |at| at.duration_since(started).as_millis() as i64);
            println!(
                "round {round}: {:.1} MB, {} ms of clip: segments {} ms, joined {} ms, thumbnail {} ms",
                saved.size_bytes as f64 / 1e6,
                saved.duration_ms,
                ms(saved.times.segments),
                ms(saved.times.joined),
                ms(saved.times.thumbnail),
            );
            assert!(saved.thumbnail.is_some());
        }
    }

    const AUDIO_LIST_NAME: &str = super::super::folder::AUDIO_LIST;

    #[test]
    fn temp_names_are_unique() {
        assert_ne!(temp_name("clip"), temp_name("clip"));
        assert!(temp_name("clip").ends_with(".tmp.mp4"));
        for kind in crate::library::names::RECORDER_TEMP_KINDS {
            let name = temp_name(kind);
            assert!(crate::library::names::is_recorder_temp(Path::new(&name)), "{name}");
        }
    }
}
