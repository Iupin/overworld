//! One clip's normalisation: measure, write a temporary file beside the clip, verify, and put
//! it in the clip's place with the quick trim's crash-safe replace (`trim::replace_file`:
//! flushed, one write-through rename, retried while another program has the file open for a
//! moment). The original survives any failure; after a normal failure no temporary file is
//! left (one left by a crash is removed at the next start: its kind is one of
//! `RECORDER_TEMP_KINDS`).
//!
//! Once the measurement shows that the clip must be written (a clip that needs no change, or
//! has no sound, is recorded as it is), and before any writing, the job checks cheaply that the
//! work can be used now: the clip can be replaced (no other program has it open without letting
//! it be replaced) and its drive has room for the copy ([`SPACE_MARGIN`] beyond the clip's size;
//! a drive whose free space cannot be read is treated as full). Otherwise it waits
//! ([`Outcome::Deferred`]) without writing. A verified result whose replace was refused
//! is kept ([`Kept`]) and only the replace is tried again; it is removed when the job is
//! dropped (or by the start-up sweep after a crash).
//!
//! No lock is held while FFmpeg runs. The library gate is taken only to put the result in
//! place (the result is already flushed to the disk), and only after checking that the clip is
//! still the one that was measured (same file, same size and modified time, same mix);
//! otherwise the job is deferred and done again.
//!
//! A finished job logs one line: the clip's id (no file or game name), its loudness before and
//! after, the gain, whether the limiter was used, and how long the try took.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::MutexGuard;
use std::time::{Duration, Instant, SystemTime};

use super::{finished_line, is_cancelled, measure_mix, write_checked, MixSource, Plan, Tools, Transformed};
use crate::error::{AppError, Result};
use crate::library::names::recorder_temp_name;
use crate::library::Library;
use crate::types::{Clip, ClipLoudness};

/// The temporary file's kind in its name (see `library::names::recorder_temp_name`).
pub const TEMP_KIND: &str = "loudness";

/// Free space the clip's drive must keep beyond the copy the job writes (the clip's size):
/// room for the recorder's buffer and for saves while the job runs, when the clips and the
/// buffer share a drive. Fixed and generous: 2 GiB is several minutes of the buffer at the
/// highest bitrate.
pub const SPACE_MARGIN: u64 = 2 * 1024 * 1024 * 1024;

/// How long the check that the clip can be replaced waits for another program (or the
/// player's video element) to let go of it before the job waits for a later try.
pub const REPLACEABLE_WAIT: Duration = Duration::from_secs(2);

/// What the user is told while a clip waits because another program has it open.
pub const IN_USE_MESSAGE: &str = "This clip is in use; it will be normalised later.";

/// A clip to normalise.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Request {
    pub clip_id: i64,
    /// The user asked for it (the "Normalise" action), not a save.
    pub asked: bool,
    /// The player that has the clip open let go of its file for this (it waits for the job).
    pub released: bool,
}

/// Why a job waits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WaitKind {
    /// Something in the app has the clip (a folder move, its export, the player). It ends by
    /// itself and the queue is told; such waits are not counted as attempts.
    Busy,
    /// Another program has the clip open.
    InUse,
    /// The clip's drive has too little free space for the copy.
    NoSpace,
    /// Anything else: the clip changed meanwhile, the library stayed busy, FFmpeg is missing.
    Other,
}

/// A job that cannot finish now (see [`Outcome::Deferred`]).
#[derive(Debug)]
pub struct Deferral {
    pub kind: WaitKind,
    /// Why, for the log (for the user too where [`Deferral::user_message`] says so).
    pub why: String,
    /// A verified result whose replace was refused, for a retry of only the replace.
    pub kept: Option<Kept>,
}

impl Deferral {
    pub fn new(kind: WaitKind, why: impl Into<String>) -> Deferral {
        Deferral { kind, why: why.into(), kept: None }
    }

    /// What the user is told (the Player, the clip menu's toast).
    pub fn user_message(&self) -> String {
        match self.kind {
            WaitKind::InUse => IN_USE_MESSAGE.into(),
            WaitKind::NoSpace => self.why.clone(),
            WaitKind::Busy | WaitKind::Other => format!("It will be normalised later ({}).", self.why),
        }
    }
}

/// How a job ended.
#[derive(Debug)]
pub enum Outcome {
    /// The library has the clip's new state.
    Done(Clip),
    /// Not now: tried again later (see [`WaitKind`]).
    Deferred(Deferral),
    /// Stopped by a cancel (a change to the clip, a folder move, quitting).
    Cancelled,
    /// The clip is no longer in the library.
    Gone,
    /// Not wanted any more: queued by a save, and the setting was turned off meanwhile.
    Skipped,
    Failed(AppError),
}

/// FFmpeg and the replace, for one job ([`super::FfmpegTools`] and `trim::replace_file` in
/// the app; fakes in the tests).
pub trait JobTools: Tools {
    /// Whether `clip` can be replaced now (see [`replaceable`]); the error is the refusal.
    fn replaceable(&self, clip: &Path) -> std::io::Result<()>;
    /// Writes `temp` to the disk (so the replace under the library gate is quick).
    fn flush(&self, temp: &Path) -> std::io::Result<()>;
    /// Puts `temp` in the place of `clip` (see `trim::replace_with`).
    fn replace(&self, temp: &Path, clip: &Path) -> std::io::Result<()>;
}

/// What a job needs from the app.
pub trait Host {
    fn library(&self) -> &Library;
    /// Why `clip` cannot be worked on now (a clips-folder move, its export, open in the
    /// player unless `released`), if so.
    fn busy(&self, clip: &Clip, released: bool) -> Option<String>;
    /// Whether "Normalise clip loudness" is on (a save's job is skipped once it is off).
    fn setting_on(&self) -> bool;
    /// Free bytes on the drive of `dir`; `None` when unknown.
    fn free_space(&self, dir: &Path) -> Option<u64>;
    /// The tools (holding FFmpeg for the job); an error while FFmpeg is missing.
    fn tools(&self) -> Result<Box<dyn JobTools + '_>>;
    /// The library gate (rescans, moves and changes to clip files), waited for a moment;
    /// `None` while it stays taken.
    fn gate(&self) -> Option<MutexGuard<'_, ()>>;
}

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Removes the temporary file unless it was put in place.
#[derive(Debug)]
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

/// A verified, flushed result whose replace was refused (another program had the clip open):
/// the next try only replaces, if the clip is still the one it was made from. Dropping it
/// removes the file.
#[derive(Debug)]
pub struct Kept {
    temp: TempFile,
    /// The clip as it was measured.
    clip: Clip,
    stamp: (u64, SystemTime),
    /// The verified result (its loudness is recorded when it is put in place).
    result: Transformed,
}

impl Kept {
    /// The kept file (for the tests and the log).
    pub fn path(&self) -> &Path {
        self.temp.path()
    }

    /// A kept result for `path` of no clip in particular (the queue's tests).
    #[cfg(test)]
    pub(crate) fn for_tests(path: PathBuf) -> Kept {
        Kept {
            temp: TempFile(Some(path.clone())),
            clip: Clip {
                id: 0,
                path,
                game_id: String::new(),
                game_name: String::new(),
                name: String::new(),
                created_at: 0,
                duration_ms: 0,
                size_bytes: 0,
                thumbnail_path: None,
                tags: vec![],
                tracks: vec![],
                origin: None,
                loudness: None,
                favourite: false,
            },
            stamp: (0, SystemTime::UNIX_EPOCH),
            result: Transformed {
                before: super::Measured { integrated_lufs: -30.0, true_peak_dbtp: -10.0 },
                plan: super::Plan::Apply { gain_db: 7.0, limiter: false },
                after_lufs: -23.0,
                written: true,
            },
        }
    }
}

/// A file's size and modified time: changed by anything that rewrote it.
fn stamp(path: &Path) -> Option<(u64, SystemTime)> {
    let meta = std::fs::metadata(path).ok()?;
    Some((meta.len(), meta.modified().ok()?))
}

/// Whether `clip` can be replaced now: opens it for deletion, sharing everything (so the check
/// itself is in no one's way). Windows refuses it (sharing violation) exactly when another
/// program has the file open without allowing it to be deleted or renamed, which is what
/// would make the replace fail.
pub fn replaceable(clip: &Path) -> std::io::Result<()> {
    use std::os::windows::fs::OpenOptionsExt;
    const DELETE: u32 = 0x0001_0000;
    const SHARE_READ_WRITE_DELETE: u32 = 0x1 | 0x2 | 0x4;
    std::fs::OpenOptions::new().access_mode(DELETE).share_mode(SHARE_READ_WRITE_DELETE).open(clip).map(drop)
}

/// [`replaceable`], waiting up to `limit` while the refusal is a sharing one (a player that
/// was just told to let go of the file may still have it for a moment).
pub fn wait_replaceable(clip: &Path, limit: Duration) -> std::io::Result<()> {
    let deadline = Instant::now() + limit;
    loop {
        match replaceable(clip) {
            Err(e) if crate::trim::briefly_locked(&e) && Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(100))
            }
            other => return other,
        }
    }
}

/// The deferral for a refused replace check, or the failure when it was not a sharing refusal.
fn refused(e: std::io::Error, kept: Option<Kept>) -> Outcome {
    if crate::trim::briefly_locked(&e) {
        Outcome::Deferred(Deferral { kept, ..Deferral::new(WaitKind::InUse, format!("the clip is open in another program ({e})")) })
    } else {
        Outcome::Failed(AppError::Io(std::io::Error::new(
            e.kind(),
            format!("could not replace the clip with the normalised file; the clip was not changed ({e})"),
        )))
    }
}

fn gib(bytes: u64) -> String {
    format!("{:.1} GB", bytes as f64 / (1u64 << 30) as f64)
}

/// Normalises clip `req.clip_id` (see the module notes), or only puts `kept` in its place when
/// the clip is still the one it was made from. `cancel` stops it while FFmpeg runs.
pub fn run(host: &dyn Host, req: &Request, kept: Option<Kept>, cancel: &AtomicBool) -> Outcome {
    let Ok(clip) = host.library().get(req.clip_id) else {
        return Outcome::Gone;
    };
    if !req.asked && !host.setting_on() {
        return Outcome::Skipped;
    }
    if let Some(why) = host.busy(&clip, req.released) {
        return Outcome::Deferred(Deferral { kept, ..Deferral::new(WaitKind::Busy, why) });
    }
    let tools = match host.tools() {
        Ok(tools) => tools,
        Err(e) => return Outcome::Deferred(Deferral { kept, ..Deferral::new(WaitKind::Other, e.message()) }),
    };
    let Some(before) = stamp(&clip.path) else {
        return Outcome::Failed(AppError::Io(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            format!("{} no longer exists", clip.path.display()),
        )));
    };
    let begun = Instant::now();
    let what = format!("clip {}", clip.id);
    let logged = |outcome: Outcome, done: &Transformed| {
        if matches!(outcome, Outcome::Done(_)) {
            crate::applog::info(&finished_line(&what, done, begun.elapsed()));
        }
        outcome
    };
    if let Some(k) = kept {
        if k.clip.path == clip.path && k.clip.tracks == clip.tracks && k.stamp == before {
            let loudness = k.result.loudness();
            let result = k.result.clone();
            let outcome = put_in_place(host, &*tools, &clip, before, Some((k.temp, k.result)), loudness, req.released);
            return logged(outcome, &result);
        }
        // The clip changed since: the kept result is stale (removed here) and the job is done
        // again.
    }
    let probed = match tools.probe(&clip.path) {
        Ok(p) => p,
        Err(e) => return failed_or_in_use(&*tools, &clip.path, e),
    };
    let Some(source) = MixSource::of(&clip.tracks, &probed) else {
        // No sound: nothing to normalise, and the action is not offered again.
        let silent = ClipLoudness { before_lufs: None, after_lufs: None };
        let outcome = put_in_place(host, &*tools, &clip, before, None, silent, req.released);
        if matches!(outcome, Outcome::Done(_)) {
            crate::applog::info(&format!("{what}: no sound, nothing to normalise"));
        }
        return outcome;
    };
    let measured = match measure_mix(&*tools, &clip.path, &source, cancel) {
        Ok(m) => m,
        Err(e) if is_cancelled(&e) => return Outcome::Cancelled,
        Err(e) => return failed_or_in_use(&*tools, &clip.path, e),
    };
    if matches!(measured.plan, Plan::Keep(_)) {
        // Nothing to write: recorded as it is, whether or not the clip could be replaced now.
        let done = measured.unwritten();
        return logged(put_in_place(host, &*tools, &clip, before, None, done.loudness(), req.released), &done);
    }
    // A write is needed. Cheap checks first: nothing is written that could not be put in
    // place now.
    if let Err(e) = tools.replaceable(&clip.path) {
        return refused(e, None);
    }
    let folder = clip.path.parent().unwrap_or(Path::new("."));
    if let Some(short) = space_shortfall(host.free_space(folder), before.0) {
        return Outcome::Deferred(Deferral::new(WaitKind::NoSpace, short));
    }
    let n = TEMP_COUNTER.fetch_add(1, Ordering::SeqCst);
    let temp = TempFile(Some(folder.join(recorder_temp_name(TEMP_KIND, std::process::id(), n))));
    let done = match write_checked(&*tools, &clip.path, &probed, temp.path(), &source, measured, cancel, &mut |_| {}) {
        Ok(done) => done,
        Err(e) if is_cancelled(&e) => return Outcome::Cancelled,
        Err(e) => return Outcome::Failed(e),
    };
    if cancel.load(Ordering::SeqCst) {
        return Outcome::Cancelled;
    }
    let outcome = put_in_place(host, &*tools, &clip, before, Some((temp, done.clone())), done.loudness(), req.released);
    logged(outcome, &done)
}

/// The outcome when reading the clip failed with `e`: a wait when another program holds the
/// clip without sharing it (the read failed because of that), else the failure.
fn failed_or_in_use(tools: &dyn JobTools, clip: &Path, e: AppError) -> Outcome {
    match tools.replaceable(clip) {
        Err(refusal) if crate::trim::briefly_locked(&refusal) => refused(refusal, None),
        _ => Outcome::Failed(e),
    }
}

/// Why a copy of `size` bytes may not be written to a drive with `free` bytes free (`None`:
/// unknown), if it may not: it must leave [`SPACE_MARGIN`]. When the free space cannot be
/// read, the copy is not written either (the safer side: a full drive would stop the
/// recorder's buffer; the query only fails for a folder that cannot be reached, where the
/// write would fail too).
pub fn space_shortfall(free: Option<u64>, size: u64) -> Option<String> {
    let needed = size.saturating_add(SPACE_MARGIN);
    match free {
        None => Some(SPACE_UNKNOWN_MESSAGE.into()),
        Some(free) if free < needed => Some(format!(
            "There is not enough free space on the clip's drive to normalise it: it needs {} free, {} is.",
            gib(needed),
            gib(free)
        )),
        Some(_) => None,
    }
}

/// What the user is told when the free space of the clip's drive cannot be read.
pub const SPACE_UNKNOWN_MESSAGE: &str =
    "The free space on the clip's drive could not be checked, so it was not normalised yet.";

/// Checks the clip is unchanged and free and, under the library gate, puts `written` (if any)
/// in its place and records `loudness`. A result that could not be put in place only because
/// the clip is busy or open elsewhere is kept for the next try.
fn put_in_place(
    host: &dyn Host,
    tools: &dyn JobTools,
    clip: &Clip,
    before: (u64, SystemTime),
    written: Option<(TempFile, Transformed)>,
    loudness: ClipLoudness,
    released: bool,
) -> Outcome {
    let keep = |written: Option<(TempFile, Transformed)>| {
        written.map(|(temp, result)| Kept { temp, clip: clip.clone(), stamp: before, result })
    };
    if let Some((temp, _)) = &written {
        // Outside the gate: the flush of a large file takes a moment.
        if let Err(e) = tools.flush(temp.path()) {
            return Outcome::Failed(AppError::Io(std::io::Error::new(
                e.kind(),
                format!("could not write the normalised file to the disk; the clip was not changed ({e})"),
            )));
        }
        if let Err(e) = tools.replaceable(&clip.path) {
            return refused(e, keep(written));
        }
    }
    let Some(_gate) = host.gate() else {
        return Outcome::Deferred(Deferral { kept: keep(written), ..Deferral::new(WaitKind::Other, "the library is busy") });
    };
    let Ok(current) = host.library().get(clip.id) else {
        return Outcome::Gone;
    };
    if current.path != clip.path || current.tracks != clip.tracks || stamp(&clip.path) != Some(before) {
        return Outcome::Deferred(Deferral::new(WaitKind::Other, "the clip changed meanwhile"));
    }
    if let Some(why) = host.busy(&current, released) {
        return Outcome::Deferred(Deferral { kept: keep(written), ..Deferral::new(WaitKind::Busy, why) });
    }
    let size = match written {
        None => None,
        Some((mut temp, result)) => {
            if let Err(e) = tools.replace(temp.path(), &clip.path) {
                return refused(e, keep(Some((temp, result))));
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

/// The real tools: the given FFmpeg, the crash-safe replace.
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
    fn replaceable(&self, clip: &Path) -> std::io::Result<()> {
        wait_replaceable(clip, REPLACEABLE_WAIT)
    }

    fn flush(&self, temp: &Path) -> std::io::Result<()> {
        flush_file(temp)
    }

    fn replace(&self, temp: &Path, clip: &Path) -> std::io::Result<()> {
        crate::trim::replace_file(temp, clip)
    }
}

/// Writes `file`'s contents to the disk (FlushFileBuffers).
pub fn flush_file(file: &Path) -> std::io::Result<()> {
    std::fs::OpenOptions::new().write(true).open(file)?.sync_all()
}

#[cfg(test)]
#[path = "job_tests.rs"]
mod tests;
