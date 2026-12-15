//! Quick trim (design 2026-12-14, section 2): cuts the ends off a clip without re-encoding.
//!
//! Every stream is copied as it is (video, the mix and every source track with its title),
//! so the cut is instant and lossless. The start lands on the key frame at or before the
//! requested start (the recorder writes one every second): the output starts exactly at
//! that key frame, so the file plays from its first frame everywhere and needs no edit list
//! that hides frames before the start. Before cutting, one quick FFmpeg run finds that key
//! frame (see [`keyframe_probe_args`]); the cut then seeks to it exactly (see [`trim_args`]).
//!
//! The clip is never lost: the cut is written to a temporary file beside the clip, checked
//! (it must probe, have video, last more than 0 s and within [`LENGTH_TOLERANCE_MS`] of the
//! span from the key frame it starts at to the asked end, and keep every audio track with its
//! title), written to the disk, and only then
//! renamed over the original (one write-through rename on the same volume: a crash or power
//! loss leaves either the old or the new file, never one whose contents were lost; see
//! [`replace_with`]).
//! After a normal failure the temporary file is removed; one left by a crash is removed at
//! the next start like the recorder's own (it is one of `RECORDER_TEMP_KINDS`).

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime};

use crate::editor::probe::{self, Probed};
use crate::error::{AppError, Result};
use crate::library::names::recorder_temp_name;
use crate::library::{Library, ReplacedFile};
use crate::recorder::child;
use crate::types::Clip;

/// The shortest clip a trim may leave (the UI's handles keep at least this far apart).
pub const MIN_SPAN_MS: i64 = 1000;
/// How far before the asked start the cut may begin: it starts at the key frame at or before
/// the start (one every second in recorded clips); a clip whose key frames are further apart
/// is left to the Editor.
pub const MAX_DRIFT_MS: i64 = 2000;
/// How far the result's length may be from the span it covers (from the key frame it starts
/// at to the asked end): the end rounds to a frame or an audio packet.
pub const LENGTH_TOLERANCE_MS: i64 = 1000;
/// The temporary file's kind in its name (see `library::names::recorder_temp_name`).
pub const TEMP_KIND: &str = "trim";
/// Upper bound for the stream copy of a long clip (it only reads and writes the file).
const CUT_TIMEOUT: Duration = Duration::from_secs(600);
/// Upper bound for the key-frame probe (it reads one packet).
const PROBE_TIMEOUT: Duration = Duration::from_secs(20);
/// How long a replace that Windows refuses (the file is briefly open in a virus scanner or
/// Explorer's thumbnailer) is retried.
const REPLACE_RETRY: Duration = Duration::from_secs(2);
const REPLACE_POLL: Duration = Duration::from_millis(100);
/// How long a trim waits for a library rescan or an audio change to finish before it is
/// refused as busy.
pub const GATE_WAIT: Duration = Duration::from_secs(2);

/// Messages start with a `[trim-...]` marker: the UI shows them without their kind's label
/// (see `AppError::message`) and without the marker (`errorMessage`).
pub const BUSY_MESSAGE: &str =
    "[trim-busy] The library is busy (a rescan or an audio change is running). Try the trim again in a moment.";
pub const NOTHING_TO_TRIM_MESSAGE: &str = "[trim-nothing] Nothing to trim: the selection is the whole clip.";

/// What the trim needs done outside this module: FFmpeg runs, the replace and the
/// thumbnail. [`FfmpegOps`] in the app; fakes in the tests.
pub trait TrimOps {
    /// `ffmpeg -i` of `file`.
    fn probe(&self, file: &Path) -> Result<Probed>;
    /// The key frame at or before `start_ms`, in microseconds from the start of the file.
    fn keyframe_us(&self, clip: &Path, start_ms: i64) -> Result<i64>;
    /// Writes the cut from `seek_us` to `end_ms` of `clip` to `out`.
    fn cut(&self, clip: &Path, out: &Path, seek_us: i64, end_ms: i64) -> Result<()>;
    /// Puts `temp` in the place of `clip` (see [`replace_file`]).
    fn replace(&self, temp: &Path, clip: &Path) -> std::io::Result<()>;
    /// A new thumbnail of `clip`; `None` if it cannot be made.
    fn thumbnail(&self, clip: &Path, duration_ms: i64) -> Option<PathBuf>;
}

/// The trimmed file.
#[derive(Debug, Clone, PartialEq)]
pub struct TrimmedFile {
    pub duration_ms: i64,
    pub size_bytes: i64,
    /// Where the cut really starts in the old clip (the key frame), in milliseconds.
    pub start_ms: i64,
}

// ---- arguments ----

/// Finds the key frame at or before `start_ms`: seeks there (FFmpeg's input seek lands on the
/// key frame at or before the position) and writes the first video packet as `framecrc` to
/// stderr (see [`parse_keyframe_offset`]). With `-copyts -start_at_zero` its pts is the key
/// frame's own time from the start of the file, the time `-ss` takes; without, FFmpeg
/// would print it relative to the position, rounded to the stream's time base, and a seek
/// to the sum could land just short of the key frame and take the one before.
pub fn keyframe_probe_args(clip: &Path, start_ms: i64) -> Vec<String> {
    let mut args = strings(&["-hide_banner", "-v", "error", "-copyts", "-start_at_zero", "-ss"]);
    args.push(position_arg(start_ms.saturating_mul(1000)));
    args.push("-i".into());
    args.push(path_arg(clip));
    args.extend(strings(&["-map", "0:v:0", "-c", "copy", "-frames:v", "1", "-f", "framecrc", "pipe:2"]));
    args
}

/// The first video packet's pts as `(pts, tb_num, tb_den)` (seconds = pts * num / den), from
/// `framecrc` output (`#tb 0: 1/15360` then `0, <dts>, <pts>, ...`); `None` if there is none.
pub fn parse_keyframe_offset(text: &str) -> Option<(i64, i64, i64)> {
    let (num, den) = text.lines().find_map(|line| {
        let (num, den) = line.trim().strip_prefix("#tb 0:")?.trim().split_once('/')?;
        Some((num.trim().parse::<i64>().ok()?, den.trim().parse::<i64>().ok()?))
    })?;
    if num <= 0 || den <= 0 {
        return None;
    }
    let pts = text.lines().find_map(|line| {
        let mut fields = line.trim().strip_prefix("0,")?.split(',');
        let _dts = fields.next()?;
        fields.next()?.trim().parse::<i64>().ok()
    })?;
    Some((pts, num, den))
}

/// The key frame's time (its pts in the stream's time base) in whole microseconds, rounded up
/// so that a seek to it lands on that key frame and not on the one before (FFmpeg rounds a
/// seek position down to the stream's time base). Never below 0.
pub fn keyframe_us(pts: i64, tb_num: i64, tb_den: i64) -> i64 {
    let scaled = i128::from(pts) * i128::from(tb_num) * 1_000_000;
    let den = i128::from(tb_den.max(1));
    // Ceiling division for either sign.
    let us = -((-scaled).div_euclid(den));
    i64::try_from(us.max(0)).unwrap_or(i64::MAX)
}

/// `seconds.micros`, as FFmpeg takes a position.
pub fn position_arg(us: i64) -> String {
    let us = us.max(0);
    format!("{}.{:06}", us / 1_000_000, us % 1_000_000)
}

/// The cut: from the key frame at `seek_us` (no seek at 0) to `end_ms`, every stream copied
/// with its metadata (the audio tracks' titles are their `handler_name`), the index at the
/// front for quick starts.
pub fn trim_args(clip: &Path, out: &Path, seek_us: i64, end_ms: i64) -> Vec<String> {
    let mut args = strings(&["-hide_banner", "-v", "error", "-y"]);
    if seek_us > 0 {
        args.push("-ss".into());
        args.push(position_arg(seek_us));
    }
    args.push("-to".into());
    args.push(position_arg(end_ms.saturating_mul(1000)));
    args.push("-i".into());
    args.push(path_arg(clip));
    args.extend(strings(&[
        "-map", "0", "-c", "copy", "-map_metadata", "0", "-movflags", "+faststart", "-f", "mp4",
    ]));
    args.push(path_arg(out));
    args
}

fn strings(items: &[&str]) -> Vec<String> {
    items.iter().map(|s| s.to_string()).collect()
}

/// A path as one argument (as the recorder passes them).
fn path_arg(p: &Path) -> String {
    p.to_string_lossy().into_owned()
}

// ---- the trim ----

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Removes the temporary file unless it was renamed.
struct TempFile(Option<PathBuf>);

impl Drop for TempFile {
    fn drop(&mut self) {
        if let Some(path) = self.0.take() {
            let _ = std::fs::remove_file(path);
        }
    }
}

fn refused(message: impl Into<String>) -> AppError {
    AppError::InvalidInput(message.into())
}

/// `end_ms` within the clip (an end past it is its end), once the span is one a trim can
/// make: it starts at or after 0, leaves at least [`MIN_SPAN_MS`] and cuts something off.
fn checked_end(start_ms: i64, end_ms: i64, duration_ms: i64) -> Result<i64> {
    if start_ms < 0 {
        return Err(refused("[trim-span] The trim cannot start before the clip's start."));
    }
    let end_ms = end_ms.min(duration_ms);
    if start_ms == 0 && end_ms >= duration_ms {
        return Err(refused(NOTHING_TO_TRIM_MESSAGE));
    }
    if end_ms - start_ms < MIN_SPAN_MS {
        return Err(refused("[trim-span] A trimmed clip must be at least 1 s long."));
    }
    Ok(end_ms)
}

/// Whether the cut checks out against the source and the span it covers (`expected_ms`, from
/// the key frame the cut starts at to the asked end); why not if it does not.
fn check_result(result: &Probed, source: &Probed, expected_ms: i64) -> std::result::Result<(), String> {
    if result.video.is_none() {
        return Err("it has no video".into());
    }
    let length_ms = (result.duration_s * 1000.0).round() as i64;
    if length_ms <= 0 {
        return Err("it is empty".into());
    }
    if (length_ms - expected_ms).abs() > LENGTH_TOLERANCE_MS {
        return Err(format!(
            "it lasts {:.1} s instead of about {:.1} s",
            length_ms as f64 / 1000.0,
            expected_ms as f64 / 1000.0
        ));
    }
    if result.audio_titles != source.audio_titles {
        return Err(format!(
            "its audio tracks are {:?} instead of {:?}",
            result.audio_titles, source.audio_titles
        ));
    }
    Ok(())
}

/// Trims the file at `clip` to `start_ms..end_ms` (see the module notes). The original is
/// unchanged after any error, and no temporary file is left.
pub fn trim_file(ops: &dyn TrimOps, clip: &Path, start_ms: i64, end_ms: i64) -> Result<TrimmedFile> {
    let source = ops.probe(clip)?;
    if source.video.is_none() {
        return Err(refused("[trim-no-video] This clip has no video to trim."));
    }
    let duration_ms = (source.duration_s * 1000.0).round() as i64;
    let end_ms = checked_end(start_ms, end_ms, duration_ms)?;
    let seek_us = if start_ms > 0 { ops.keyframe_us(clip, start_ms)? } else { 0 };
    if seek_us > start_ms.saturating_mul(1000) {
        return Err(AppError::Ffmpeg(format!(
            "could not find a key frame to start the trim at: the first one found is at {} after {}",
            position_arg(seek_us),
            position_arg(start_ms.saturating_mul(1000))
        )));
    }
    let early_ms = start_ms - seek_us / 1000;
    if early_ms > MAX_DRIFT_MS {
        return Err(refused(format!(
            "[trim-keyframes] This clip's key frames are too far apart for a quick trim (it would \
             start {:.1} s early). Use the Editor to cut it exactly.",
            early_ms as f64 / 1000.0
        )));
    }

    let folder = clip.parent().unwrap_or(Path::new("."));
    let n = TEMP_COUNTER.fetch_add(1, Ordering::SeqCst);
    let mut temp = TempFile(Some(folder.join(recorder_temp_name(TEMP_KIND, std::process::id(), n))));
    let temp_path = temp.0.clone().unwrap_or_default();
    ops.cut(clip, &temp_path, seek_us, end_ms)?;

    let result = ops.probe(&temp_path).map_err(|e| check_failed(&e.message()))?;
    // The cut starts at the key frame, up to MAX_DRIFT_MS before the asked start.
    check_result(&result, &source, end_ms - seek_us / 1000).map_err(|why| check_failed(&why))?;

    ops.replace(&temp_path, clip).map_err(|e| {
        AppError::Io(std::io::Error::new(
            e.kind(),
            format!(
                "[trim-in-use] Overworld could not replace the clip with the trimmed file; \
                 is it open in another program? The clip was not changed. ({e})"
            ),
        ))
    })?;
    temp.0 = None;

    let size_bytes = std::fs::metadata(clip).map_or(0, |m| i64::try_from(m.len()).unwrap_or(i64::MAX));
    Ok(TrimmedFile {
        duration_ms: (result.duration_s * 1000.0).round() as i64,
        size_bytes,
        start_ms: seek_us / 1000,
    })
}

fn check_failed(why: &str) -> AppError {
    AppError::Ffmpeg(format!(
        "[trim-check] The trimmed file did not check out ({why}); the clip was not changed."
    ))
}

/// Whether Windows refused the rename because a file is open elsewhere (worth retrying).
pub(crate) fn briefly_locked(e: &std::io::Error) -> bool {
    const ERROR_ACCESS_DENIED: i32 = 5;
    const ERROR_SHARING_VIOLATION: i32 = 32;
    e.kind() == std::io::ErrorKind::PermissionDenied
        || matches!(e.raw_os_error(), Some(ERROR_ACCESS_DENIED | ERROR_SHARING_VIOLATION))
}

/// Puts `temp` in the place of `clip` (see [`replace_with`]) on the real file system.
pub fn replace_file(temp: &Path, clip: &Path) -> std::io::Result<()> {
    replace_with(&DiskSteps, temp, clip)
}

/// The two steps of a replace ([`DiskSteps`]; a fake in the tests).
pub trait ReplaceSteps {
    /// Gives `temp` the creation time `created` (best effort: only the date Explorer shows),
    /// then writes it to the disk; an error if it could not be written.
    fn flush(&self, temp: &Path, created: Option<SystemTime>) -> std::io::Result<()>;
    /// Renames `temp` over `clip` in one step.
    fn rename(&self, temp: &Path, clip: &Path) -> std::io::Result<()>;
}

/// Puts `temp` in the place of `clip`, as crash-safe as Windows allows:
/// - the trimmed file is written to the disk first (FFmpeg's writes may still sit in the
///   cache), so a crash or power loss after the rename cannot leave the clip's name on a
///   file whose contents never reached the disk; if that fails the clip is not touched;
/// - then one rename over the clip (atomic on the same volume), which returns only once it
///   is on the disk too: a crash leaves either the old or the new file.
///
/// The rename is retried for a moment while Windows refuses because the clip is briefly
/// open elsewhere. The file keeps the original's creation time (Explorer's "Date
/// created"); its modified time is the trim's.
pub fn replace_with(steps: &dyn ReplaceSteps, temp: &Path, clip: &Path) -> std::io::Result<()> {
    let created = std::fs::metadata(clip).and_then(|m| m.created()).ok();
    steps.flush(temp, created)?;
    let deadline = Instant::now() + REPLACE_RETRY;
    loop {
        match steps.rename(temp, clip) {
            Ok(()) => return Ok(()),
            Err(e) if briefly_locked(&e) && Instant::now() < deadline => std::thread::sleep(REPLACE_POLL),
            Err(e) => return Err(e),
        }
    }
}

/// The real replace steps.
pub struct DiskSteps;

impl ReplaceSteps for DiskSteps {
    fn flush(&self, temp: &Path, created: Option<SystemTime>) -> std::io::Result<()> {
        use std::os::windows::fs::FileTimesExt;
        let file = std::fs::OpenOptions::new().write(true).open(temp)?;
        if let Some(created) = created {
            let _ = file.set_times(std::fs::FileTimes::new().set_created(created));
        }
        // FlushFileBuffers: the contents and the metadata are on the disk when it returns.
        file.sync_all()
    }

    fn rename(&self, temp: &Path, clip: &Path) -> std::io::Result<()> {
        use windows::core::HSTRING;
        use windows::Win32::Storage::FileSystem::{MoveFileExW, MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH};
        // SAFETY: both strings are valid, NUL-terminated wide strings for the call's length.
        unsafe {
            MoveFileExW(
                &HSTRING::from(temp.as_os_str()),
                &HSTRING::from(clip.as_os_str()),
                MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
            )
        }
        .map_err(|e| win32_io_error(&e))
    }
}

/// A Windows error as an I/O error with its Win32 code (so `briefly_locked` sees it).
fn win32_io_error(e: &windows::core::Error) -> std::io::Error {
    let code = e.code().0 as u32;
    if code & 0xFFFF_0000 == 0x8007_0000 {
        std::io::Error::from_raw_os_error((code & 0xFFFF) as i32)
    } else {
        std::io::Error::other(e.message())
    }
}

/// Trims library clip `id` and updates its row: duration, size and thumbnail change; id,
/// name, game, tags, tracks and creation time stay (so does its place in the library, which
/// is by creation time). `discard_draft` is called once the file was trimmed (an Editor
/// draft no longer fits the shorter clip). If the row cannot be updated after the file was
/// trimmed, the error says so (`[trim-library]`): the clip is trimmed, its row shows the old
/// length and size.
pub fn trim_clip(
    ops: &dyn TrimOps,
    library: &Library,
    id: i64,
    start_ms: i64,
    end_ms: i64,
    discard_draft: impl FnOnce(i64),
) -> Result<Clip> {
    let clip = library.get(id)?;
    let trimmed = trim_file(ops, &clip.path, start_ms, end_ms)?;
    discard_draft(id);
    let thumbnail = ops.thumbnail(&clip.path, trimmed.duration_ms);
    let file = ReplacedFile {
        path: clip.path.clone(),
        name: clip.name.clone(),
        duration_ms: trimmed.duration_ms,
        size_bytes: trimmed.size_bytes,
        thumbnail_path: thumbnail.clone().or_else(|| clip.thumbnail_path.clone()),
        tracks: clip.tracks.clone(),
        // The mix is copied as it is: a normalised clip stays normalised.
        loudness: clip.loudness,
    };
    library.replace_clip_file(id, file).map_err(|e| {
        if let Some(new) = &thumbnail {
            let _ = std::fs::remove_file(new);
        }
        crate::applog::error(&format!("clip {id} was trimmed, but its library entry was not updated: {e}"));
        AppError::Io(std::io::Error::other(format!(
            "{LIBRARY_NOT_UPDATED_MESSAGE} ({})",
            e.message()
        )))
    })
}

/// A trim that changed the file but not its library entry.
pub const LIBRARY_NOT_UPDATED_MESSAGE: &str = "[trim-library] The clip was trimmed, but Overworld could not \
     update it in the library, so its length and size there are the old ones";

/// Takes the library gate (held by rescans, audio changes and clips-folder moves; the update
/// install waits while it is held) for a trim: waits up to `wait` for it, then refuses with
/// [`BUSY_MESSAGE`].
pub fn library_gate(gate: &Mutex<()>, wait: Duration) -> Result<MutexGuard<'_, ()>> {
    let deadline = Instant::now() + wait;
    loop {
        match gate.try_lock() {
            Ok(guard) => return Ok(guard),
            Err(std::sync::TryLockError::Poisoned(p)) => return Ok(p.into_inner()),
            Err(std::sync::TryLockError::WouldBlock) if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(std::sync::TryLockError::WouldBlock) => return Err(refused(BUSY_MESSAGE)),
        }
    }
}

/// The real operations: the given FFmpeg, thumbnails in `thumbs_dir`.
pub struct FfmpegOps<'a> {
    pub ffmpeg: &'a Path,
    pub thumbs_dir: &'a Path,
}

impl TrimOps for FfmpegOps<'_> {
    fn probe(&self, file: &Path) -> Result<Probed> {
        probe::probe(self.ffmpeg, file)
    }

    fn keyframe_us(&self, clip: &Path, start_ms: i64) -> Result<i64> {
        let out = child::run(self.ffmpeg, &keyframe_probe_args(clip, start_ms), None, PROBE_TIMEOUT)?;
        let found = out.status.success().then(|| parse_keyframe_offset(&out.stderr)).flatten();
        let (pts, num, den) = found.ok_or_else(|| {
            AppError::Ffmpeg(format!(
                "could not find a key frame to start the trim at: {}",
                crate::applog::last_lines(&out.stderr, 3)
            ))
        })?;
        Ok(keyframe_us(pts, num, den))
    }

    fn cut(&self, clip: &Path, out: &Path, seek_us: i64, end_ms: i64) -> Result<()> {
        let run = child::run(self.ffmpeg, &trim_args(clip, out, seek_us, end_ms), None, CUT_TIMEOUT)?;
        if run.status.success() {
            Ok(())
        } else {
            Err(AppError::Ffmpeg(format!(
                "trimming the clip failed: {}",
                crate::applog::last_lines(&run.stderr, 5)
            )))
        }
    }

    fn replace(&self, temp: &Path, clip: &Path) -> std::io::Result<()> {
        replace_file(temp, clip)
    }

    fn thumbnail(&self, clip: &Path, duration_ms: i64) -> Option<PathBuf> {
        crate::recorder::save::thumbnail(self.ffmpeg, clip, self.thumbs_dir, duration_ms)
    }
}

#[cfg(test)]
#[path = "trim_tests.rs"]
mod tests;
