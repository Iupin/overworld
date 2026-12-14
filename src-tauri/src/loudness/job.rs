//! One clip's normalisation: measure, write a temporary file beside the clip, verify, and put
//! it in the clip's place with the quick trim's crash-safe replace (`trim::replace_file`:
//! flushed, one write-through rename, retried while another program has the file open for a
//! moment). The original survives any failure; after a normal failure no temporary file is
//! left (one left by a crash is removed at the next start: its kind is one of
//! `RECORDER_TEMP_KINDS`).
//!
//! No lock is held while FFmpeg runs. The library gate is taken only to put the result in
//! place, and only after checking that the clip is still the one that was measured (same
//! file, same size and modified time, same mix); otherwise the job is deferred and done again.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::MutexGuard;
use std::time::SystemTime;

use super::{is_cancelled, transform, MixSource, Tools};
use crate::error::{AppError, Result};
use crate::library::names::recorder_temp_name;
use crate::library::Library;
use crate::types::{Clip, ClipLoudness};

/// The temporary file's kind in its name (see `library::names::recorder_temp_name`).
pub const TEMP_KIND: &str = "loudness";

/// A clip to normalise.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Request {
    pub clip_id: i64,
    /// The user asked for it (the "Normalise" action), not a save.
    pub asked: bool,
    /// The player that has the clip open let go of its file for this (it waits for the job).
    pub released: bool,
}

/// How a job ended.
#[derive(Debug)]
pub enum Outcome {
    /// The library has the clip's new state.
    Done(Clip),
    /// Not now (the clip is busy, open, changed meanwhile or held by another program, or
    /// FFmpeg is missing): tried again later. The reason is for the log.
    Deferred(String),
    /// Stopped by a cancel (a change to the clip, a folder move, quitting).
    Cancelled,
    /// The clip is no longer in the library.
    Gone,
    Failed(AppError),
}

/// FFmpeg and the replace, for one job ([`super::FfmpegTools`] and `trim::replace_file` in
/// the app; fakes in the tests).
pub trait JobTools: Tools {
    /// Puts `temp` in the place of `clip` (see `trim::replace_with`).
    fn replace(&self, temp: &Path, clip: &Path) -> std::io::Result<()>;
}

/// What a job needs from the app.
pub trait Host {
    fn library(&self) -> &Library;
    /// Why `clip` cannot be worked on now (a clips-folder move, its export, open in the
    /// player unless `released`), if so.
    fn busy(&self, clip: &Clip, released: bool) -> Option<String>;
    /// The tools (holding FFmpeg for the job); an error while FFmpeg is missing.
    fn tools(&self) -> Result<Box<dyn JobTools + '_>>;
    /// The library gate (rescans, moves and changes to clip files), waited for a moment;
    /// `None` while it stays taken.
    fn gate(&self) -> Option<MutexGuard<'_, ()>>;
}

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Removes the temporary file unless it was put in place.
struct TempFile(Option<PathBuf>);

impl TempFile {
    fn path(&self) -> &Path {
        self.0.as_deref().unwrap_or(Path::new(""))
    }
}

impl Drop for TempFile {
    fn drop(&mut self) {
        if let Some(path) = self.0.take() {
            let _ = std::fs::remove_file(path);
        }
    }
}

/// A file's size and modified time: changed by anything that rewrote it.
fn stamp(path: &Path) -> Option<(u64, SystemTime)> {
    let meta = std::fs::metadata(path).ok()?;
    Some((meta.len(), meta.modified().ok()?))
}

/// Normalises clip `req.clip_id` (see the module notes). `cancel` stops it while FFmpeg runs.
pub fn run(host: &dyn Host, req: &Request, cancel: &AtomicBool) -> Outcome {
    let Ok(clip) = host.library().get(req.clip_id) else {
        return Outcome::Gone;
    };
    if let Some(why) = host.busy(&clip, req.released) {
        return Outcome::Deferred(why);
    }
    let tools = match host.tools() {
        Ok(tools) => tools,
        Err(e) => return Outcome::Deferred(e.message()),
    };
    let Some(before) = stamp(&clip.path) else {
        return Outcome::Failed(AppError::Io(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            format!("{} no longer exists", clip.path.display()),
        )));
    };
    let probed = match tools.probe(&clip.path) {
        Ok(p) => p,
        Err(e) => return Outcome::Failed(e),
    };
    let Some(source) = MixSource::of(&clip.tracks, &probed) else {
        // No sound: nothing to normalise, and the action is not offered again.
        let silent = ClipLoudness { before_lufs: None, after_lufs: None };
        return put_in_place(host, &*tools, &clip, before, None, silent, req.released);
    };
    let folder = clip.path.parent().unwrap_or(Path::new("."));
    let n = TEMP_COUNTER.fetch_add(1, Ordering::SeqCst);
    let temp = TempFile(Some(folder.join(recorder_temp_name(TEMP_KIND, std::process::id(), n))));
    let done = match transform(&*tools, &clip.path, &probed, temp.path(), &source, false, cancel) {
        Ok(done) => done,
        Err(e) if is_cancelled(&e) => return Outcome::Cancelled,
        Err(e) => return Outcome::Failed(e),
    };
    if cancel.load(Ordering::SeqCst) {
        return Outcome::Cancelled;
    }
    let written = done.written.then_some(temp);
    put_in_place(host, &*tools, &clip, before, written, done.loudness(), req.released)
}

/// Under the library gate: checks the clip is unchanged and free, puts `written` (if any) in
/// its place and records `loudness`.
fn put_in_place(
    host: &dyn Host,
    tools: &dyn JobTools,
    clip: &Clip,
    before: (u64, SystemTime),
    written: Option<TempFile>,
    loudness: ClipLoudness,
    released: bool,
) -> Outcome {
    let Some(_gate) = host.gate() else {
        return Outcome::Deferred("the library is busy".into());
    };
    let Ok(current) = host.library().get(clip.id) else {
        return Outcome::Gone;
    };
    if current.path != clip.path || current.tracks != clip.tracks || stamp(&clip.path) != Some(before) {
        return Outcome::Deferred("the clip changed meanwhile".into());
    }
    if let Some(why) = host.busy(&current, released) {
        return Outcome::Deferred(why);
    }
    let size = match written {
        None => None,
        Some(mut temp) => {
            if let Err(e) = tools.replace(temp.path(), &clip.path) {
                return if crate::trim::briefly_locked(&e) {
                    Outcome::Deferred(format!("the clip is open in another program ({e})"))
                } else {
                    Outcome::Failed(AppError::Io(std::io::Error::new(
                        e.kind(),
                        format!("could not replace the clip with the normalised file; the clip was not changed ({e})"),
                    )))
                };
            }
            temp.0 = None;
            std::fs::metadata(&clip.path).ok().map(|m| i64::try_from(m.len()).unwrap_or(i64::MAX))
        }
    };
    match host.library().set_loudness(clip.id, Some(loudness), size) {
        Ok(clip) => Outcome::Done(clip),
        Err(e) => {
            crate::applog::error(&format!(
                "clip {} was normalised, but its library entry was not updated: {e}",
                clip.id
            ));
            Outcome::Failed(e)
        }
    }
}

/// The real tools: the given FFmpeg at low priority, the crash-safe replace.
pub struct FfmpegJobTools<'a> {
    pub tools: super::FfmpegTools<'a>,
}

impl Tools for FfmpegJobTools<'_> {
    fn probe(&self, file: &Path) -> Result<crate::editor::probe::Probed> {
        self.tools.probe(file)
    }

    fn run(&self, args: &[String], cancel: &AtomicBool) -> Result<crate::recorder::child::RunOutput> {
        self.tools.run(args, cancel)
    }
}

impl JobTools for FfmpegJobTools<'_> {
    fn replace(&self, temp: &Path, clip: &Path) -> std::io::Result<()> {
        crate::trim::replace_file(temp, clip)
    }
}

#[cfg(test)]
#[path = "job_tests.rs"]
mod tests;
