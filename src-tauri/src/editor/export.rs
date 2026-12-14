//! Exporting an edit: render to a temporary file beside the clip ([`render`]), then, once
//! the result is verified, add it to the library or put it in the original's place
//! ([`finish`]). Nothing touches the original file or its library row before `finish`, and
//! `finish` changes the original only once the new file is safely in place.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use super::graph::{self, EncoderChoice, ExportCommand, OutputTrack};
use super::model::{self, ClipFacts, EditProject};
use super::probe::{self, MediaFacts};
use super::progress::{eta_s, fraction};
use super::run::{self, RunEnd};
use crate::error::{AppError, Result};
use crate::library::names::{recorder_temp_name, sanitize_file_name, unique_path};
use crate::library::{Library, NewClip};
use crate::recorder::child;
use crate::recorder::command::thumbnail_args;
use crate::types::{Clip, ClipLoudness, ClipTrack, VideoEncoder};
use crate::encoder::RateControl;

/// Shortest result the export makes.
pub const MIN_RESULT_S: f64 = 0.1;
const THUMB_TIMEOUT: Duration = Duration::from_secs(60);

/// Fixed starts of the export's error messages the UI tells apart (the kinds stay
/// `invalidInput` / `io`): cancelled, busy, and kept as a new clip (followed by
/// `[clip <id>]`).
pub const CANCELLED_PREFIX: &str = "[export-cancelled]";
pub const BUSY_PREFIX: &str = "[export-busy]";
pub const KEPT_AS_NEW_PREFIX: &str = "[export-kept-as-new]";
/// The message of the error an export ends with when it was cancelled.
pub const CANCELLED_MESSAGE: &str = "[export-cancelled] The export was cancelled.";
/// The message when an export is refused because the edit changes nothing.
pub const UNCHANGED_MESSAGE: &str = "[export-unchanged] Nothing has changed yet \u{2014} there is nothing to export.";

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Deletes its file when dropped, unless taken.
#[derive(Debug)]
pub struct TempFile(Option<PathBuf>);

impl TempFile {
    fn path(&self) -> &Path {
        self.0.as_deref().unwrap_or(Path::new(""))
    }

    fn keep(mut self) -> PathBuf {
        self.0.take().unwrap_or_default()
    }
}

impl Drop for TempFile {
    fn drop(&mut self) {
        if let Some(path) = self.0.take() {
            let _ = std::fs::remove_file(path);
        }
    }
}

/// A verified render waiting to be added to the library.
#[derive(Debug)]
pub struct Rendered {
    temp: TempFile,
    /// The clip as it was when the export started.
    pub original: Clip,
    pub duration_ms: i64,
    pub tracks: Vec<OutputTrack>,
    /// Made before finishing (see [`Rendered::make_thumbnail`]); deleted if unused.
    thumbnail: Option<PathBuf>,
    /// Set once the mix was normalised (see [`Rendered::normalise_mix`]).
    pub loudness: Option<ClipLoudness>,
}

impl Rendered {
    /// The rendered temporary file (deleted when this is dropped unfinished).
    pub fn path(&self) -> &Path {
        self.temp.path()
    }

    /// Makes the clip's thumbnail now, from the rendered file, so finishing (which holds
    /// the library guard) does not wait for ffmpeg. Named after `name`.
    pub fn make_thumbnail(&mut self, ffmpeg: &Path, thumbs_dir: &Path, name: &str) {
        self.thumbnail = thumbnail_named(ffmpeg, self.temp.path(), thumbs_dir, &sanitize_file_name(name), self.duration_ms);
    }

    /// Brings the render's mix to the loudness target (see `loudness`), as the recorder's
    /// clips are: measured, then (unless it is already right) rewritten from the render's
    /// own tracks, which are the edit's tracks with their gains, so the mix is the Editor's
    /// mix with one gain. Runs before finishing, so the result goes into the library
    /// normalised; at normal priority (the user waits for it), reporting the fraction of this
    /// phase done to `progress`. Refused, the edit kept as rendered, when the clip's drive has
    /// too little free space for a second copy (`loudness::job::SPACE_MARGIN` beyond it) or its
    /// free space cannot be read (`loudness::job::space_shortfall`). A cancel stops it with the
    /// export's cancelled error. Logs one line with the result (the clip's id, no names).
    pub fn normalise_mix(&mut self, ffmpeg: &Path, cancel: &AtomicBool, progress: &mut dyn FnMut(f64)) -> Result<()> {
        if self.tracks.is_empty() {
            return Ok(());
        }
        // The render is beside the clip it edits, so its folder's drive is the clip's.
        let folder = self.temp.path().parent().unwrap_or(Path::new(".")).to_path_buf();
        let size = std::fs::metadata(self.temp.path()).map(|m| m.len()).unwrap_or(0);
        if let Some(why) = crate::loudness::job::space_shortfall(crate::ffmpeg::store::free_space(&folder), size) {
            return Err(AppError::Io(std::io::Error::other(why)));
        }
        let out = TempFile(Some(folder.join(recorder_temp_name(
            "edit",
            std::process::id(),
            TEMP_COUNTER.fetch_add(1, Ordering::SeqCst),
        ))));
        let tools = crate::loudness::FfmpegTools { ffmpeg, background: false };
        let probed = crate::loudness::Tools::probe(&tools, self.temp.path())?;
        let count = self.tracks.len();
        let source = crate::loudness::MixSource::Tracks { count, mix: (1..=count as u32).collect() };
        let begun = std::time::Instant::now();
        let done = crate::loudness::transform(&tools, self.temp.path(), &probed, out.path(), &source, false, cancel, progress)
            .map_err(|e| {
                if crate::loudness::is_cancelled(&e) {
                    AppError::InvalidInput(CANCELLED_MESSAGE.into())
                } else {
                    e
                }
            })?;
        crate::applog::info(&crate::loudness::finished_line(
            &format!("export of clip {}", self.original.id),
            &done,
            begun.elapsed(),
        ));
        if done.written {
            // The first render goes (its file is removed when dropped).
            self.temp = out;
        }
        self.loudness = Some(done.loudness());
        Ok(())
    }
}

impl Drop for Rendered {
    fn drop(&mut self) {
        if let Some(t) = self.thumbnail.take() {
            let _ = std::fs::remove_file(t);
        }
    }
}

/// What a render needs.
pub struct RenderJob<'a> {
    pub ffmpeg: &'a Path,
    pub clip: &'a Clip,
    pub project: &'a EditProject,
    pub encoder: EncoderChoice,
    /// Where the filter-graph file goes (the editor's cache folder).
    pub work_dir: &'a Path,
    pub cancel: &'a AtomicBool,
}

/// Probes the clip, validates the edit, renders it and verifies the result. `on_progress`
/// gets the fraction done (0..=1) and an ETA in seconds.
pub fn render(job: RenderJob, on_progress: &mut dyn FnMut(f64, Option<f64>)) -> Result<Rendered> {
    let probed = probe::probe(job.ffmpeg, &job.clip.path)?;
    let facts = probe::media_facts(&probed, &job.clip.tracks)?;
    let project = validated(job.project, job.clip.id, &facts)?;
    let folder = job
        .clip
        .path
        .parent()
        .ok_or_else(|| AppError::InvalidInput("the clip has no folder".into()))?;
    let temp = TempFile(Some(folder.join(recorder_temp_name(
        "edit",
        std::process::id(),
        TEMP_COUNTER.fetch_add(1, Ordering::SeqCst),
    ))));
    if let Err(e) = std::fs::File::create(temp.path()) {
        // Only a folder that is not there is "unavailable"; anything else (access denied,
        // a full disk, a path too long) is reported as it is.
        return Err(if folder.is_dir() {
            AppError::Io(std::io::Error::new(
                e.kind(),
                format!("cannot write the export beside the clip in {}: {e}", folder.display()),
            ))
        } else {
            AppError::ClipsDirUnavailable(folder.to_path_buf())
        });
    }
    std::fs::create_dir_all(job.work_dir)?;
    let graph_file = TempFile(Some(job.work_dir.join(format!(
        "export-{}-{}.txt",
        std::process::id(),
        TEMP_COUNTER.fetch_add(1, Ordering::SeqCst)
    ))));

    let build = |encoder: &EncoderChoice| {
        graph::build(&project, &facts, encoder, &job.clip.path, graph_file.path(), temp.path())
    };
    let mut encoder = job.encoder.clone();
    let mut cmd = build(&encoder);
    std::fs::write(graph_file.path(), &cmd.graph)?;
    let started = Instant::now();
    let expected = cmd.expected_s;
    let mut best = 0.0_f64;
    let mut report = |s: super::progress::Snapshot| {
        // Never backwards (a hardware attempt that fails may have reported some), and 1
        // only once the result is verified (a failed run also ends with `end`).
        best = best.max(fraction(s.out_time_s, expected).min(0.999));
        on_progress(best, eta_s(started.elapsed(), best));
    };
    let limits = |cmd: &ExportCommand| run::Limits::new(cmd.expected_s, cmd.decode_ahead_s);
    let mut end = run::run(job.ffmpeg, &cmd.args, limits(&cmd), job.cancel, &mut report)?;
    if let RunEnd::Failed { message, frames: 0 } = &end {
        if encoder.encoder != VideoEncoder::Cpu {
            // The hardware encoder did not open (e.g. its session limit while a game
            // records): once more with the CPU encoder.
            crate::applog::warn(&format!(
                "export: {} failed before the first frame ({message}); retrying with the CPU encoder",
                crate::encoder::ffmpeg_name(encoder.encoder.clone())
            ));
            encoder = EncoderChoice {
                encoder: VideoEncoder::Cpu,
                rate_control: RateControl::Constant,
                bitrate: encoder.bitrate,
            };
            cmd = build(&encoder);
            end = run::run(job.ffmpeg, &cmd.args, limits(&cmd), job.cancel, &mut report)?;
        }
    }
    match end {
        RunEnd::Done => {}
        RunEnd::Cancelled => return Err(AppError::InvalidInput(CANCELLED_MESSAGE.into())),
        RunEnd::Failed { message, .. } => {
            return Err(AppError::Ffmpeg(format!("the export failed: {message}")))
        }
    }
    let duration_ms = verify(job.ffmpeg, temp.path(), &cmd, facts.fps.as_f64())?;
    on_progress(1.0, Some(0.0));
    Ok(Rendered {
        temp,
        original: job.clip.clone(),
        duration_ms,
        tracks: cmd.tracks,
        thumbnail: None,
        loudness: None,
    })
}

/// The edit validated against the probed clip; refused when it changes nothing or would
/// be shorter than [`MIN_RESULT_S`].
pub fn validated(project: &EditProject, clip_id: i64, facts: &MediaFacts) -> Result<EditProject> {
    let clip_facts = ClipFacts {
        clip_id,
        duration_s: facts.duration_s,
        tracks: facts.tracks.iter().map(|t| t.index).collect(),
    };
    let project = model::validate(project, &clip_facts).map_err(AppError::InvalidInput)?;
    if model::is_unchanged(&project, &clip_facts) {
        return Err(AppError::InvalidInput(UNCHANGED_MESSAGE.into()));
    }
    if graph::snapped_length(&project.segments, facts.fps) < MIN_RESULT_S {
        return Err(AppError::InvalidInput(format!(
            "the edited clip would be shorter than {MIN_RESULT_S} s"
        )));
    }
    Ok(project)
}

/// Checks the rendered file before the library is touched: it has video, the expected
/// audio streams and about the expected length. Returns its duration in ms.
fn verify(ffmpeg: &Path, file: &Path, cmd: &ExportCommand, fps: f64) -> Result<i64> {
    let probed = probe::probe(ffmpeg, file)?;
    let fail = |why: String| Err(AppError::Ffmpeg(format!("the exported file is not right: {why}")));
    if probed.video.is_none() {
        return fail("it has no video".into());
    }
    let audio = if cmd.tracks.is_empty() { 0 } else { cmd.tracks.len() + 1 };
    if probed.audio_titles.len() != audio {
        return fail(format!(
            "{} audio tracks instead of {audio}",
            probed.audio_titles.len()
        ));
    }
    // The container's duration has 10 ms steps and includes the audio's last packet.
    let tolerance = 0.1 + 2.0 / fps;
    if (probed.duration_s - cmd.expected_s).abs() > tolerance {
        return fail(format!(
            "{:.3} s long instead of {:.3} s",
            probed.duration_s, cmd.expected_s
        ));
    }
    Ok((probed.duration_s * 1000.0).round() as i64)
}

/// What finishing needs besides the render.
pub struct FinishContext<'a> {
    pub library: &'a Library,
    pub ffmpeg: &'a Path,
    pub thumbs_dir: &'a Path,
    /// Moves a file to the Recycle Bin.
    pub recycle: &'a dyn Fn(&Path) -> Result<()>,
    /// Whether the export was cancelled: asked one last time before anything changes.
    pub cancelled: &'a dyn Fn() -> bool,
}

/// Puts the render in the library: a new clip beside the original (same game, creation
/// time and tags), or, with `replace`, in the original's place (the original goes to the
/// Recycle Bin; the clip keeps its id and tags). A clip deleted meanwhile is finished as a
/// new clip. If the original cannot be recycled, the render is kept as a new clip and the
/// error says so ([`KEPT_AS_NEW_PREFIX`]).
///
/// A cancel that came before this point stops it (the render is removed, nothing changed);
/// from here on a cancel is too late: the library and the original are being changed.
pub fn finish(rendered: Rendered, name: &str, replace: bool, ctx: &FinishContext) -> Result<Clip> {
    // The last check, immediately before the first step that cannot be taken back.
    if (ctx.cancelled)() {
        return Err(AppError::InvalidInput(CANCELLED_MESSAGE.into()));
    }
    let current = ctx.library.get(rendered.original.id).ok();
    let stem = sanitize_file_name(name);
    match current {
        Some(current) if replace => replace_original(rendered, current, &stem, ctx),
        current => {
            let base = current.unwrap_or_else(|| rendered.original.clone());
            add_new(rendered, &base, &stem, ctx, &base.path)
        }
    }
}

fn folder_of(path: &Path) -> Result<&Path> {
    path.parent()
        .ok_or_else(|| AppError::InvalidInput(format!("{} has no folder", path.display())))
}

/// Adds the render as a new clip named `stem` (numbered if taken) beside `base`, with
/// `base`'s game, creation time and tags. `not_free` also counts as taken (the original
/// being replaced). If the library refuses it, the file and its thumbnail are removed
/// again (nothing changed).
fn add_new(mut rendered: Rendered, base: &Clip, stem: &str, ctx: &FinishContext, not_free: &Path) -> Result<Clip> {
    let loudness = rendered.loudness;
    let folder = folder_of(&base.path)?.to_path_buf();
    let path = move_to_free_name(rendered.temp.path(), &folder, stem, not_free)?;
    let _moved = std::mem::replace(&mut rendered.temp, TempFile(None)).keep();
    let thumbnail = rendered
        .thumbnail
        .take()
        .or_else(|| thumbnail(ctx.ffmpeg, &path, ctx.thumbs_dir, rendered.duration_ms));
    let clip = ctx.library.add_clip_with_tags(
        NewClip {
            name: file_stem(&path),
            path: path.clone(),
            game_id: base.game_id.clone(),
            game_name: base.game_name.clone(),
            created_at: base.created_at,
            duration_ms: rendered.duration_ms,
            size_bytes: file_size(&path),
            thumbnail_path: thumbnail.clone(),
            tracks: tracks_of(&rendered.tracks),
        },
        &base.tags,
    );
    if clip.is_err() {
        if let Some(t) = thumbnail {
            let _ = std::fs::remove_file(t);
        }
        let _ = std::fs::remove_file(&path);
    }
    match (clip, loudness) {
        (Ok(clip), Some(loudness)) => Ok(ctx.library.set_loudness(clip.id, Some(loudness), None).unwrap_or_else(|e| {
            // The clip is there, only shown as not normalised (the action offers it again).
            crate::applog::warn(&format!("export: clip {} is normalised, but the library could not record it: {e}", clip.id));
            clip
        })),
        (clip, _) => clip,
    }
}

/// The error for a render kept as a new clip instead of replacing the original.
fn kept_as_new(clip: &Clip, why: &str) -> AppError {
    AppError::Io(std::io::Error::other(format!(
        "{KEPT_AS_NEW_PREFIX} [clip {}] {why} The edit was saved as a new clip, \"{}\".",
        clip.id, clip.name
    )))
}

/// Replaces `current` with the render, in an order where every step leaves a playable
/// file the library (or the next rescan) knows:
/// 1. the render is moved to a visible, free name beside the original (never the
///    original's own path; if the user kept the original's name this is "<name> (2)");
/// 2. it is added to the library as a clip of its own, with the original's game, time and
///    tags;
/// 3. the original goes to the Recycle Bin (if it cannot, step 2's clip is the result,
///    reported as kept as a new clip);
/// 4. the original's row takes over the new file and step 2's row goes (one transaction:
///    the id and tags stay);
/// 5. if the original's name was the target, the file is renamed to it (best effort).
///
/// A crash after 1 leaves the original untouched and the edit as a file a rescan adds;
/// after 2 or 3, the edit as a tagged clip (after 3 the original's row points at a file in
/// the Recycle Bin and a rescan drops it); after 4, the replaced clip under the free name.
fn replace_original(rendered: Rendered, current: Clip, stem: &str, ctx: &FinishContext) -> Result<Clip> {
    let original = current.path.clone();
    let wanted_original_name = original
        .file_stem()
        .is_some_and(|s| s.to_string_lossy().eq_ignore_ascii_case(stem));
    // Steps 1 and 2.
    let staged = add_new(rendered, &current, stem, ctx, &original)?;
    // Step 3.
    let recycled = original
        .try_exists()
        .map_err(AppError::from)
        .and_then(|exists| if exists { (ctx.recycle)(&original) } else { Ok(()) })
        .and_then(|()| match original.try_exists() {
            Ok(false) => Ok(()),
            _ => Err(AppError::Io(std::io::Error::other("the file is still there"))),
        });
    if let Err(e) = recycled {
        crate::applog::warn(&format!(
            "export: could not move {} to the Recycle Bin ({e}); keeping the edit as a new clip",
            original.display()
        ));
        return Err(kept_as_new(
            &staged,
            &format!("The original clip could not be moved to the Recycle Bin ({e}), so it was kept."),
        ));
    }
    // Step 4.
    let replaced = match ctx.library.take_over(current.id, staged.id) {
        Ok(clip) => clip,
        Err(e) => {
            crate::applog::warn(&format!("export: could not update clip {}: {e}", current.id));
            return Err(kept_as_new(
                &staged,
                &format!(
                    "The original clip went to the Recycle Bin, but its library entry could not \
                     be updated ({e})."
                ),
            ));
        }
    };
    // Step 5.
    if wanted_original_name && !same_path(&replaced.path, &original) {
        match ctx.library.rename_clip(replaced.id, stem) {
            Ok(renamed) => return Ok(renamed),
            // Still a success: the returned clip carries the name it really has.
            Err(e) => crate::applog::warn(&format!(
                "export: clip {} could not take back the name \"{stem}\" ({e}); it is now \"{}\" at {}",
                replaced.id,
                replaced.name,
                replaced.path.display()
            )),
        }
    }
    Ok(replaced)
}

fn same_path(a: &Path, b: &Path) -> bool {
    a.as_os_str().eq_ignore_ascii_case(b.as_os_str())
}

fn tracks_of(tracks: &[OutputTrack]) -> Vec<ClipTrack> {
    tracks
        .iter()
        .zip(1u32..)
        .map(|(t, index)| ClipTrack {
            index,
            label: t.label.clone(),
            in_mix: true,
        })
        .collect()
}

fn file_size(path: &Path) -> i64 {
    std::fs::metadata(path).map_or(0, |m| i64::try_from(m.len()).unwrap_or(i64::MAX))
}

fn file_stem(path: &Path) -> String {
    path.file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// Moves `from` to the first free `folder\stem[ (n)].mp4` (never over an existing file;
/// `not_free` counts as taken), retrying if a name is taken in the meantime.
fn move_to_free_name(from: &Path, folder: &Path, stem: &str, not_free: &Path) -> Result<PathBuf> {
    let mut last_error = None;
    for _ in 0..20 {
        let target = unique_path(folder, stem, "mp4", |p| {
            p.as_os_str().eq_ignore_ascii_case(not_free.as_os_str()) || p.exists()
        });
        match move_no_replace(from, &target) {
            Ok(()) => return Ok(target),
            Err(e) => last_error = Some(e),
        }
    }
    Err(last_error.unwrap_or_else(|| AppError::Io(std::io::Error::other("no free name"))))
}

/// Moves a file without ever replacing one (copying across drives if needed).
pub fn move_no_replace(from: &Path, to: &Path) -> Result<()> {
    use windows::core::HSTRING;
    use windows::Win32::Storage::FileSystem::{
        MoveFileExW, MOVEFILE_COPY_ALLOWED, MOVEFILE_WRITE_THROUGH,
    };
    // SAFETY: both strings are valid, NUL-terminated wide strings for the call's length.
    unsafe {
        MoveFileExW(
            &HSTRING::from(from.as_os_str()),
            &HSTRING::from(to.as_os_str()),
            MOVEFILE_COPY_ALLOWED | MOVEFILE_WRITE_THROUGH,
        )
    }
    .map_err(|e| AppError::Io(std::io::Error::other(format!("cannot move {} to {}: {e}", from.display(), to.display()))))
}

/// A thumbnail of `clip` in `thumbs_dir` (as the recorder makes one); `None` on failure.
fn thumbnail(ffmpeg: &Path, clip: &Path, thumbs_dir: &Path, duration_ms: i64) -> Option<PathBuf> {
    let stem = clip.file_stem()?.to_str()?.to_string();
    thumbnail_named(ffmpeg, clip, thumbs_dir, &stem, duration_ms)
}

/// [`thumbnail`] under the name `stem` (numbered if taken).
fn thumbnail_named(ffmpeg: &Path, clip: &Path, thumbs_dir: &Path, stem: &str, duration_ms: i64) -> Option<PathBuf> {
    std::fs::create_dir_all(thumbs_dir).ok()?;
    let jpg = unique_path(thumbs_dir, stem, "jpg", |p| p.exists());
    let out = child::run(ffmpeg, &thumbnail_args(clip, &jpg, duration_ms), None, THUMB_TIMEOUT).ok()?;
    (out.status.success() && jpg.is_file()).then_some(jpg)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::fs;

    struct Setup {
        _dir: tempfile::TempDir,
        root: PathBuf,
        lib: Library,
        clip: Clip,
    }

    fn setup() -> Setup {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().to_path_buf();
        let game = root.join("Clips").join("Ember Run");
        fs::create_dir_all(&game).unwrap();
        let path = game.join("Ember Run 2026-12-14 10-00-00.mp4");
        fs::write(&path, b"original").unwrap();
        let lib = Library::open_in_memory().unwrap();
        let clip = lib
            .add_clip_with_tags(
                NewClip {
                    path,
                    game_id: "steam:1".into(),
                    game_name: "Ember Run".into(),
                    name: "Ember Run 2026-12-14 10-00-00".into(),
                    created_at: 1_800_000_000,
                    duration_ms: 30_000,
                    size_bytes: 8,
                    thumbnail_path: None,
                    tracks: vec![
                        ClipTrack { index: 1, label: "Game".into(), in_mix: true },
                        ClipTrack { index: 2, label: "Microphone".into(), in_mix: false },
                    ],
                },
                &["boss".into(), "funny".into()],
            )
            .unwrap();
        Setup { _dir: dir, root, lib, clip }
    }

    fn rendered(s: &Setup) -> (Rendered, PathBuf) {
        let temp = s.clip.path.parent().unwrap().join(recorder_temp_name("edit", 1, 99));
        fs::write(&temp, b"edited").unwrap();
        (
            Rendered {
                thumbnail: None,
                loudness: None,
                temp: TempFile(Some(temp.clone())),
                original: s.clip.clone(),
                duration_ms: 4_000,
                tracks: vec![OutputTrack { source_index: 2, label: "Microphone".into() }],
            },
            temp,
        )
    }

    fn ctx<'a>(s: &'a Setup, recycle: &'a dyn Fn(&Path) -> Result<()>) -> FinishContext<'a> {
        FinishContext {
            library: &s.lib,
            ffmpeg: Path::new(r"C:\no\ffmpeg.exe"),
            thumbs_dir: &s.root,
            recycle,
            cancelled: &|| false,
        }
    }

    fn never(_: &Path) -> Result<()> {
        panic!("must not recycle")
    }

    #[test]
    fn a_new_clip_sits_beside_the_original_with_its_game_time_and_tags() {
        let s = setup();
        let (r, temp) = rendered(&s);
        let clip = finish(r, "Best: run?", false, &ctx(&s, &never)).unwrap();
        assert_ne!(clip.id, s.clip.id);
        assert_eq!(clip.path, s.clip.path.parent().unwrap().join("Best run.mp4"));
        assert_eq!(clip.name, "Best run");
        assert_eq!(fs::read(&clip.path).unwrap(), b"edited");
        assert_eq!((clip.game_id.as_str(), clip.created_at), ("steam:1", 1_800_000_000));
        assert_eq!(clip.tags, ["boss", "funny"]);
        assert_eq!(clip.duration_ms, 4_000);
        assert_eq!(clip.size_bytes, 6);
        assert_eq!(clip.tracks, vec![ClipTrack { index: 1, label: "Microphone".into(), in_mix: true }]);
        assert!(!temp.exists());
        assert_eq!(fs::read(&s.clip.path).unwrap(), b"original");
        assert_eq!(s.lib.get(s.clip.id).unwrap(), s.clip);
    }

    #[test]
    fn a_cancel_that_arrives_just_before_finishing_changes_nothing() {
        // Cancel pressed after the render was verified, while finishing had not yet begun
        // (e.g. it was making the thumbnail or waiting for a folder move): still stopped.
        for replace in [true, false] {
            let s = setup();
            let (mut r, temp) = rendered(&s);
            let thumb = s.root.join("early.jpg");
            fs::write(&thumb, b"jpg").unwrap();
            r.thumbnail = Some(thumb.clone());
            let context = FinishContext { cancelled: &|| true, ..ctx(&s, &never) };
            let err = finish(r, &s.clip.name, replace, &context).unwrap_err();
            assert_eq!(err.message(), CANCELLED_MESSAGE, "replace {replace}");
            assert_eq!(fs::read(&s.clip.path).unwrap(), b"original");
            assert_eq!(s.lib.list_clips().unwrap(), vec![s.clip.clone()]);
            assert!(!temp.exists() && !thumb.exists(), "the render and its thumbnail go");
        }
    }

    #[test]
    fn a_taken_name_gets_a_number() {
        let s = setup();
        let (r, _) = rendered(&s);
        let clip = finish(r, &s.clip.name, false, &ctx(&s, &never)).unwrap();
        assert_eq!(clip.name, format!("{} (2)", s.clip.name));
        assert_eq!(fs::read(&s.clip.path).unwrap(), b"original");
    }

    #[test]
    fn replacing_under_the_same_name_recycles_then_takes_its_place() {
        let s = setup();
        let (r, temp) = rendered(&s);
        let recycled = RefCell::new(vec![]);
        let recycle = |p: &Path| {
            recycled.borrow_mut().push(p.to_path_buf());
            fs::remove_file(p)?;
            Ok(())
        };
        let clip = finish(r, &s.clip.name, true, &ctx(&s, &recycle)).unwrap();
        assert_eq!(recycled.into_inner(), vec![s.clip.path.clone()]);
        assert_eq!(clip.id, s.clip.id);
        assert_eq!(clip.path, s.clip.path);
        assert_eq!(fs::read(&clip.path).unwrap(), b"edited");
        assert_eq!(clip.tags, s.clip.tags);
        assert_eq!(clip.created_at, s.clip.created_at);
        assert_eq!(clip.duration_ms, 4_000);
        assert_eq!(clip.tracks.len(), 1);
        assert!(!temp.exists());
    }

    #[test]
    fn replacing_under_a_new_name_renames_and_keeps_the_id() {
        let s = setup();
        let (r, _) = rendered(&s);
        let recycle = |p: &Path| Ok(fs::remove_file(p)?);
        let clip = finish(r, "Short version", true, &ctx(&s, &recycle)).unwrap();
        assert_eq!(clip.id, s.clip.id);
        assert_eq!(clip.name, "Short version");
        assert!(clip.path.ends_with("Short version.mp4"));
        assert!(!s.clip.path.exists());
        assert_eq!(s.lib.list_clips().unwrap().len(), 1);
    }

    #[test]
    fn a_normalised_render_arrives_in_the_library_normalised_whether_new_or_replacing() {
        let normalised = ClipLoudness { before_lufs: Some(-30.0), after_lufs: Some(-23.0) };
        let s = setup();
        let (mut r, _) = rendered(&s);
        r.loudness = Some(normalised);
        let clip = finish(r, "New", false, &ctx(&s, &never)).unwrap();
        assert_eq!(clip.loudness, Some(normalised));
        assert_eq!(s.lib.get(clip.id).unwrap().loudness, Some(normalised));
        let (mut r, _) = rendered(&s);
        r.loudness = Some(normalised);
        let recycle = |p: &Path| Ok(fs::remove_file(p)?);
        let clip = finish(r, "Replaced", true, &ctx(&s, &recycle)).unwrap();
        assert_eq!(clip.id, s.clip.id);
        assert_eq!(s.lib.get(clip.id).unwrap().loudness, Some(normalised));
        // Not normalised (the setting is off): not marked.
        let (r, _) = rendered(&s);
        let clip = finish(r, "Plain", false, &ctx(&s, &never)).unwrap();
        assert_eq!(clip.loudness, None);
    }

    #[test]
    fn a_failed_recycle_keeps_the_original_and_saves_a_new_clip() {
        for name in ["Ember Run 2026-12-14 10-00-00", "Other name"] {
            let s = setup();
            let (r, temp) = rendered(&s);
            let recycle = |_: &Path| Err(AppError::Io(std::io::Error::other("in use")));
            let err = finish(r, name, true, &ctx(&s, &recycle)).unwrap_err();
            let text = err.message();
            assert!(matches!(err, AppError::Io(_)));
            assert!(text.starts_with(KEPT_AS_NEW_PREFIX) && text.contains("saved as a new clip"), "{text}");
            assert_eq!(fs::read(&s.clip.path).unwrap(), b"original");
            assert_eq!(s.lib.get(s.clip.id).unwrap(), s.clip);
            let clips = s.lib.list_clips().unwrap();
            assert_eq!(clips.len(), 2, "{name}");
            let new = clips.iter().find(|c| c.id != s.clip.id).unwrap();
            assert!(text.contains(&format!("{KEPT_AS_NEW_PREFIX} [clip {}] ", new.id)), "{text}");
            assert_eq!(fs::read(&new.path).unwrap(), b"edited");
            assert_eq!(new.tags, s.clip.tags);
            assert!(!temp.exists());
        }
    }

    #[test]
    fn a_clip_deleted_meanwhile_is_finished_as_a_new_clip() {
        let s = setup();
        let (r, _) = rendered(&s);
        fs::remove_file(&s.clip.path).unwrap();
        s.lib.delete_clip(s.clip.id).unwrap();
        let clip = finish(r, "Kept", true, &ctx(&s, &never)).unwrap();
        assert_eq!(clip.tags, ["boss", "funny"]);
        assert_eq!(clip.game_name, "Ember Run");
    }

    #[test]
    fn a_clip_renamed_meanwhile_is_replaced_at_its_new_path() {
        let s = setup();
        let (r, _) = rendered(&s);
        let renamed = s.lib.rename_clip(s.clip.id, "Renamed").unwrap();
        let recycled = RefCell::new(vec![]);
        let recycle = |p: &Path| {
            recycled.borrow_mut().push(p.to_path_buf());
            Ok(fs::remove_file(p)?)
        };
        let clip = finish(r, "Renamed", true, &ctx(&s, &recycle)).unwrap();
        assert_eq!(recycled.into_inner(), vec![renamed.path.clone()]);
        assert_eq!(clip.path, renamed.path);
        assert_eq!(fs::read(&clip.path).unwrap(), b"edited");
    }

    #[test]
    fn a_failed_library_add_removes_the_new_file() {
        let s = setup();
        let (r, _) = rendered(&s);
        // A clip row at the target path makes the insert fail.
        let target = s.clip.path.parent().unwrap().join("Taken.mp4");
        s.lib
            .add_clip(NewClip { path: target.clone(), ..NewClip {
                path: PathBuf::new(),
                game_id: "steam:1".into(),
                game_name: "Ember Run".into(),
                name: "Taken".into(),
                created_at: 1,
                duration_ms: 1,
                size_bytes: 1,
                thumbnail_path: None,
                tracks: vec![],
            } })
            .unwrap();
        // The file itself does not exist, so the name looks free.
        assert!(finish(r, "Taken", false, &ctx(&s, &never)).is_err());
        assert!(!target.exists());
        assert_eq!(fs::read(&s.clip.path).unwrap(), b"original");
    }

    /// Opens `path` with no sharing (as another program holding it would), so it cannot be
    /// renamed or deleted while the handle lives.
    fn hold(path: &Path) -> fs::File {
        use std::os::windows::fs::OpenOptionsExt;
        fs::OpenOptions::new().read(true).share_mode(0).open(path).unwrap()
    }

    #[test]
    fn replacing_stages_the_edit_as_a_tagged_clip_before_recycling() {
        // What the library holds at the moment the original is recycled.
        let s = setup();
        let (r, _) = rendered(&s);
        let seen = RefCell::new(vec![]);
        let recycle = |p: &Path| {
            let clips = s.lib.list_clips().unwrap();
            seen.borrow_mut().extend(clips.iter().map(|c| (c.path.clone(), c.tags.clone(), fs::read(&c.path).unwrap())));
            Ok(fs::remove_file(p)?)
        };
        finish(r, &s.clip.name, true, &ctx(&s, &recycle)).unwrap();
        let seen = seen.into_inner();
        assert_eq!(seen.len(), 2, "the original and the staged edit are both clips");
        let staged = seen.iter().find(|(p, _, _)| *p != s.clip.path).unwrap();
        assert!(staged.0.ends_with(format!("{} (2).mp4", s.clip.name)), "{:?}", staged.0);
        assert_eq!((staged.1.clone(), staged.2.clone()), (s.clip.tags.clone(), b"edited".to_vec()));
    }

    #[test]
    fn replacing_when_the_final_rename_fails_keeps_the_edit_under_the_free_name() {
        let s = setup();
        let (r, _) = rendered(&s);
        let staged = s.clip.path.with_file_name(format!("{} (2).mp4", s.clip.name));
        let held = RefCell::new(None);
        let recycle = |p: &Path| {
            fs::remove_file(p)?;
            // Something holds the edit just as it is to be renamed.
            *held.borrow_mut() = Some(hold(&staged));
            Ok(())
        };
        let clip = finish(r, &s.clip.name, true, &ctx(&s, &recycle)).unwrap();
        drop(held);
        assert_eq!(clip.id, s.clip.id);
        assert_eq!(clip.path, staged);
        assert_eq!(clip.name, format!("{} (2)", s.clip.name), "the returned clip says its real name");
        assert_eq!(fs::read(&clip.path).unwrap(), b"edited");
        assert_eq!(clip.tags, s.clip.tags);
        assert_eq!(s.lib.list_clips().unwrap(), vec![clip]);
    }

    #[test]
    fn replacing_when_the_library_update_fails_keeps_the_edit_as_a_new_clip() {
        let s = setup();
        let (r, _) = rendered(&s);
        let recycle = |p: &Path| {
            fs::remove_file(p)?;
            // The original's row goes away (as a rescan would drop it): take_over fails.
            s.lib.delete_clip(s.clip.id).unwrap(); // its file is already gone: no recycling
            Ok(())
        };
        let err = finish(r, &s.clip.name, true, &ctx(&s, &recycle)).unwrap_err();
        let text = err.message();
        assert!(text.starts_with(KEPT_AS_NEW_PREFIX), "{text}");
        let clips = s.lib.list_clips().unwrap();
        assert_eq!(clips.len(), 1);
        assert_eq!(fs::read(&clips[0].path).unwrap(), b"edited");
        assert_eq!(clips[0].tags, s.clip.tags);
        assert!(text.contains(&format!("[clip {}]", clips[0].id)));
    }

    #[test]
    fn replacing_when_staging_fails_changes_nothing() {
        // The library refuses the staged clip (a row already has that path): the original
        // is not touched and nothing is recycled.
        let s = setup();
        let (r, temp) = rendered(&s);
        let staged = s.clip.path.with_file_name("Other.mp4");
        let mut taken = s.lib.get(s.clip.id).unwrap();
        taken.path = staged.clone();
        s.lib
            .add_clip(NewClip {
                path: staged.clone(),
                game_id: taken.game_id,
                game_name: taken.game_name,
                name: "Other".into(),
                created_at: 1,
                duration_ms: 1,
                size_bytes: 1,
                thumbnail_path: None,
                tracks: vec![],
            })
            .unwrap();
        assert!(finish(r, "Other", true, &ctx(&s, &never)).is_err());
        assert_eq!(fs::read(&s.clip.path).unwrap(), b"original");
        assert!(!staged.exists() && !temp.exists());
        assert_eq!(s.lib.get(s.clip.id).unwrap(), s.clip);
    }

    #[test]
    fn a_thumbnail_made_early_is_used_and_an_unused_one_removed() {
        let s = setup();
        let thumb = s.root.join("early.jpg");
        fs::write(&thumb, b"jpg").unwrap();
        let (mut r, _) = rendered(&s);
        r.thumbnail = Some(thumb.clone());
        let clip = finish(r, "With thumb", false, &ctx(&s, &never)).unwrap();
        assert_eq!(clip.thumbnail_path, Some(thumb.clone()));
        assert!(thumb.exists());
        let other = s.root.join("unused.jpg");
        fs::write(&other, b"jpg").unwrap();
        let (mut r, _) = rendered(&s);
        r.thumbnail = Some(other.clone());
        drop(r);
        assert!(!other.exists());
    }

    #[test]
    fn moves_never_replace_a_file() {
        let dir = tempfile::tempdir().unwrap();
        let (a, b) = (dir.path().join("a"), dir.path().join("b"));
        fs::write(&a, b"a").unwrap();
        fs::write(&b, b"b").unwrap();
        assert!(move_no_replace(&a, &b).is_err());
        assert_eq!(fs::read(&b).unwrap(), b"b");
        let c = dir.path().join("c");
        move_no_replace(&a, &c).unwrap();
        assert!(!a.exists() && c.exists());
    }
}
