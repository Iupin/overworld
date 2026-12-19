//! Making what the library lacks for clips a rescan added (or that FFmpeg was missing for):
//! thumbnails, durations and track lists. A clip that did not get them is tried again at later
//! rounds (the app's start, the next rescan), at most [`MAX_TRIES`] times per run of the app,
//! so a file FFmpeg cannot read is not read again at every rescan (they run on every window
//! focus), and one that failed for a moment still gets its thumbnail.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime};

use super::db::Library;
use super::rescan::FileProbe;
use crate::error::Result;
use crate::types::{Clip, Screenshot};

/// A file modified more recently than this is probably still being written (copied in by
/// hand, or an import's copy): it is left for a later round, not marked as tried.
pub const SETTLE: Duration = Duration::from_secs(60);

/// How often one clip is tried in one run of the app.
pub const MAX_TRIES: u32 = 3;

/// How often each clip was tried in this run (by clip id).
pub type Tries = HashMap<i64, u32>;

/// For each clip lacking a thumbnail or duration and tried fewer than [`MAX_TRIES`] times:
/// `make` gives what it can (a probe when the duration or tracks are missing, a thumbnail when
/// that is missing), and the clip gets what it lacked. `make` gets the clip and whether it
/// needs a probe. A file modified within [`SETTLE`] of `now` is skipped and not counted as a
/// try (it is counted as waiting).
pub fn fill_missing(
    library: &Library,
    tries: &mut Tries,
    now: SystemTime,
    mut make: impl FnMut(&Clip, bool) -> Option<(FileProbe, Option<PathBuf>)>,
) -> Result<Filled> {
    let mut filled = Filled::default();
    for clip in library.clips_missing_media()? {
        let Ok(meta) = std::fs::metadata(&clip.path) else { continue };
        let settled = meta.modified().is_ok_and(|m| settled_at(m, now));
        let tried = tries.get(&clip.id).copied().unwrap_or(0);
        if !meta.is_file() || tried >= MAX_TRIES {
            continue;
        }
        if !settled {
            filled.waiting += 1;
            continue;
        }
        let needs_probe = clip.duration_ms == 0 || clip.tracks.is_empty();
        // `None`: FFmpeg went away; not a try, the clip is tried again later.
        let Some((probe, thumbnail)) = make(&clip, needs_probe) else {
            return Ok(filled);
        };
        tries.insert(clip.id, tried + 1);
        if library.fill_missing_media(clip.id, probe.duration_ms, &probe.track_titles, thumbnail.as_deref())? {
            filled.changed += 1;
        }
        let still_missing = (clip.thumbnail_path.is_none() && thumbnail.is_none())
            || (clip.duration_ms == 0 && probe.duration_ms.is_none());
        if still_missing && tried + 1 < MAX_TRIES {
            filled.retry += 1;
        }
    }
    Ok(filled)
}

/// How many screenshot thumbnails are made between two `library-changed` events (a first
/// start that imports hundreds of screenshots must not send one event per picture).
pub const SHOT_BATCH: usize = 25;
/// How long new screenshot thumbnails wait to be told: those made this long after the last
/// telling are told at once, so slow pictures (large PNGs) show one by one as they are made,
/// while quick ones still come in batches (at most about one event a second, or per
/// [`SHOT_BATCH`]).
pub const SHOT_BATCH_INTERVAL: Duration = Duration::from_secs(1);
/// A screenshot file at least this large is slow to make into a thumbnail (a 4K PNG takes a
/// good part of a second or more): what is pending is told before it starts, rather than
/// waiting for it to finish.
pub const LARGE_SHOT_BYTES: i64 = 4 * 1024 * 1024;
/// The shortest time between two tellings that a large picture starts early (so a round of
/// large pictures sends at most about four events a second).
pub const SHOT_MIN_GAP: Duration = Duration::from_millis(250);

/// Makes the thumbnail of each screenshot lacking one whose file is there and that was tried
/// fewer than [`MAX_TRIES`] times in this run (`tries`, by screenshot id; a separate map from
/// the clips'). `make` gets the screenshot as the library has it now and gives the JPEG, or
/// `None` when it could not be made; a picture the screenshot does not take (deleted
/// meanwhile, or given one by another round) is deleted again. `batch` is told how many were
/// added each time [`SHOT_BATCH`] more have been or [`SHOT_BATCH_INTERVAL`] has passed since
/// it was last told (or since the round began), before a picture starts when that interval
/// has passed or the picture is large ([`LARGE_SHOT_BYTES`], at least [`SHOT_MIN_GAP`] after
/// the last telling), so a quick picture does not wait behind a slow one; and once more for
/// the rest at the end. No lock is held while `make` runs, so a rename or delete never waits
/// for it.
pub fn fill_screenshot_thumbnails(
    library: &Library,
    tries: &mut Tries,
    make: impl FnMut(&Screenshot) -> Option<PathBuf>,
    batch: impl FnMut(usize),
) -> Result<Filled> {
    fill_screenshot_thumbnails_timed(library, tries, make, batch, Instant::now)
}

/// [`fill_screenshot_thumbnails`] on the clock `now`.
pub fn fill_screenshot_thumbnails_timed(
    library: &Library,
    tries: &mut Tries,
    mut make: impl FnMut(&Screenshot) -> Option<PathBuf>,
    mut batch: impl FnMut(usize),
    mut now: impl FnMut() -> Instant,
) -> Result<Filled> {
    let mut filled = Filled::default();
    let mut pending = 0;
    let mut told = now();
    for shot in library.screenshots_missing_thumbnail()? {
        let tried = tries.get(&shot.id).copied().unwrap_or(0);
        if tried >= MAX_TRIES || !shot.path.is_file() {
            continue;
        }
        tries.insert(shot.id, tried + 1);
        if pending > 0 {
            let since = now().duration_since(told);
            if since >= SHOT_BATCH_INTERVAL || (shot.size_bytes >= LARGE_SHOT_BYTES && since >= SHOT_MIN_GAP) {
                batch(std::mem::take(&mut pending));
                told = now();
            }
        }
        let Some(jpg) = make(&shot) else {
            if tried + 1 < MAX_TRIES {
                filled.retry += 1;
            }
            continue;
        };
        match library.set_screenshot_thumbnail(shot.id, &shot.path, &jpg) {
            Ok(true) => {
                filled.changed += 1;
                pending += 1;
                let at = now();
                if pending == SHOT_BATCH || at.duration_since(told) >= SHOT_BATCH_INTERVAL {
                    batch(std::mem::take(&mut pending));
                    told = at;
                }
            }
            Ok(false) => {
                let _ = std::fs::remove_file(&jpg);
            }
            Err(e) => {
                let _ = std::fs::remove_file(&jpg);
                if pending > 0 {
                    batch(pending);
                }
                return Err(e);
            }
        }
    }
    if pending > 0 {
        batch(pending);
    }
    Ok(filled)
}

/// Whether a file modified at `modified` is done being written at `now`: it was modified at
/// least [`SETTLE`] before `now`, or more than [`SETTLE`] after it. A date in the future (clock
/// skew, or a copy that kept a future date) never comes closer by waiting, so waiting for it
/// would go on forever.
fn settled_at(modified: SystemTime, now: SystemTime) -> bool {
    match now.duration_since(modified) {
        Ok(age) => age >= SETTLE,
        Err(ahead) => ahead.duration() > SETTLE,
    }
}

/// What a [`fill_missing`] round did.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Filled {
    /// Clips that got something.
    pub changed: usize,
    /// Clips left because their file was modified moments ago (try after [`SETTLE`]).
    pub waiting: usize,
    /// Clips that still lack something and may be tried again (at the next start or rescan).
    pub retry: usize,
}

/// One background worker for the fill, run again when asked while it works.
pub struct Runner {
    /// (a worker runs, another round is wanted)
    state: Mutex<(bool, bool)>,
}

impl Runner {
    pub const fn new() -> Self {
        Runner { state: Mutex::new((false, false)) }
    }

    fn with<T>(&self, f: impl FnOnce(&mut (bool, bool)) -> T) -> T {
        f(&mut self.state.lock().unwrap_or_else(|p| p.into_inner()))
    }

    /// Asks for a round. `true`: no worker runs, the caller starts one (which calls
    /// [`Runner::next_round`] in a loop); `false`: the running worker goes round once more.
    pub fn request(&self) -> bool {
        self.with(|s| {
            s.1 = true;
            !std::mem::replace(&mut s.0, true)
        })
    }

    /// For the worker: whether to do (another) round; `false` ends it.
    pub fn next_round(&self) -> bool {
        self.with(|s| {
            let again = std::mem::take(&mut s.1);
            s.0 = again;
            again
        })
    }

    /// The worker could not be started.
    pub fn give_up(&self) {
        self.with(|s| *s = (false, false));
    }
}

impl Default for Runner {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    /// Long after the test files were written.
    fn far() -> SystemTime {
        SystemTime::now() + std::time::Duration::from_secs(3600)
    }

    #[test]
    fn a_rescanned_clip_gets_its_thumbnail_and_a_failing_one_is_retried_a_few_times() {
        let dir = tempfile::tempdir().unwrap();
        let lib = Library::open_in_memory().unwrap();
        let game = dir.path().join("Ember Run");
        fs::create_dir_all(&game).unwrap();
        fs::write(game.join("good.mp4"), b"x").unwrap();
        fs::write(game.join("bad.mp4"), b"x").unwrap();
        assert!(lib.rescan(dir.path(), |_| Some(5000)).unwrap());
        assert_eq!(lib.clips_missing_media().unwrap().len(), 2, "a rescan makes no thumbnails");

        let mut tries = Tries::new();
        let mut calls = Vec::new();
        let thumb = dir.path().join("good.jpg");
        let mut make = |clip: &Clip, _: bool| {
            calls.push(clip.name.clone());
            let thumbnail = (clip.name == "good").then(|| thumb.clone());
            Some((FileProbe::default(), thumbnail))
        };
        assert_eq!(fill_missing(&lib, &mut tries, far(), &mut make).unwrap(), Filled { changed: 1, waiting: 0, retry: 1 });
        let good = lib.list_clips().unwrap().into_iter().find(|c| c.name == "good").unwrap();
        assert_eq!(good.thumbnail_path, Some(thumb.clone()));
        // The failing file is tried again at the next rounds (a start, a rescan), a few times
        // in all; then no more in this run.
        for round in 2..=MAX_TRIES {
            let filled = fill_missing(&lib, &mut tries, far(), &mut make).unwrap();
            assert_eq!(filled, Filled { changed: 0, waiting: 0, retry: usize::from(round < MAX_TRIES) }, "round {round}");
        }
        assert_eq!(fill_missing(&lib, &mut tries, far(), &mut make).unwrap(), Filled::default());
        calls.sort();
        let mut wanted = vec!["bad"; MAX_TRIES as usize];
        wanted.push("good");
        assert_eq!(calls, wanted);
    }

    #[test]
    fn a_thumbnail_that_failed_once_is_made_at_the_next_round() {
        let dir = tempfile::tempdir().unwrap();
        let lib = Library::open_in_memory().unwrap();
        fs::create_dir_all(dir.path().join("G")).unwrap();
        fs::write(dir.path().join("G").join("a.mp4"), b"x").unwrap();
        lib.rescan(dir.path(), |_| Some(1000)).unwrap();
        let mut tries = Tries::new();
        let thumb = dir.path().join("a.jpg");
        let mut first = true;
        let mut make = |_: &Clip, _: bool| {
            // A transient failure the first time.
            let thumbnail = (!std::mem::replace(&mut first, false)).then(|| thumb.clone());
            Some((FileProbe::default(), thumbnail))
        };
        assert_eq!(fill_missing(&lib, &mut tries, far(), &mut make).unwrap(), Filled { changed: 0, waiting: 0, retry: 1 });
        assert_eq!(fill_missing(&lib, &mut tries, far(), &mut make).unwrap(), Filled { changed: 1, waiting: 0, retry: 0 });
        assert_eq!(lib.list_clips().unwrap()[0].thumbnail_path, Some(thumb));
    }

    #[test]
    fn without_ffmpeg_nothing_is_marked_as_tried() {
        let dir = tempfile::tempdir().unwrap();
        let lib = Library::open_in_memory().unwrap();
        fs::create_dir_all(dir.path().join("G")).unwrap();
        fs::write(dir.path().join("G").join("a.mp4"), b"x").unwrap();
        lib.rescan(dir.path(), |_| None).unwrap();
        let mut tries = Tries::new();
        assert_eq!(fill_missing(&lib, &mut tries, far(), |_, _| None).unwrap().changed, 0);
        assert!(tries.is_empty());
        let mut asked_probe = false;
        let n = fill_missing(&lib, &mut tries, far(), |_, probe| {
            asked_probe = probe;
            Some((FileProbe { duration_ms: Some(1000), track_titles: Vec::new() }, None))
        })
        .unwrap();
        assert_eq!(n.changed, 1);
        assert!(asked_probe);
        assert_eq!(lib.list_clips().unwrap()[0].duration_ms, 1000);
    }

    #[test]
    fn a_request_while_running_makes_one_more_round() {
        let r = Runner::new();
        assert!(r.request(), "the first request starts a worker");
        assert!(!r.request(), "a second one does not");
        assert!(r.next_round());
        // A rescan adds clips during the round.
        assert!(!r.request());
        assert!(r.next_round(), "so one more round");
        assert!(!r.next_round(), "then the worker ends");
        assert!(r.request(), "and a later request starts one again");
        r.give_up();
        assert!(r.request());
    }

    #[test]
    fn a_file_still_being_written_is_left_for_a_later_round() {
        let dir = tempfile::tempdir().unwrap();
        let lib = Library::open_in_memory().unwrap();
        fs::create_dir_all(dir.path().join("G")).unwrap();
        fs::write(dir.path().join("G").join("a.mp4"), b"x").unwrap();
        lib.rescan(dir.path(), |_| Some(1000)).unwrap();
        let mut tries = Tries::new();
        let mut calls = 0;
        let thumb = dir.path().join("a.jpg");
        let mut make = |_: &Clip, _: bool| {
            calls += 1;
            Some((FileProbe::default(), Some(thumb.clone())))
        };
        // Just written: not tried, not marked.
        assert_eq!(fill_missing(&lib, &mut tries, SystemTime::now(), &mut make).unwrap().changed, 0);
        assert!(tries.is_empty());
        // A minute later it is.
        let later = SystemTime::now() + std::time::Duration::from_secs(120);
        assert_eq!(fill_missing(&lib, &mut tries, later, &mut make).unwrap().changed, 1);
        assert_eq!(calls, 1);
    }

    #[test]
    fn a_file_dated_in_the_future_is_filled_and_not_waited_for_forever() {
        let dir = tempfile::tempdir().unwrap();
        let lib = Library::open_in_memory().unwrap();
        fs::create_dir_all(dir.path().join("G")).unwrap();
        let file = dir.path().join("G").join("a.mp4");
        fs::write(&file, b"x").unwrap();
        // Clock skew, or a copy that kept a future date.
        let now = SystemTime::now();
        fs::File::options()
            .write(true)
            .open(&file)
            .unwrap()
            .set_modified(now + std::time::Duration::from_secs(3 * 3600))
            .unwrap();
        lib.rescan(dir.path(), |_| Some(1000)).unwrap();
        let mut tries = Tries::new();
        let thumb = dir.path().join("a.jpg");
        let filled = fill_missing(&lib, &mut tries, now, |_, _| Some((FileProbe::default(), Some(thumb.clone())))).unwrap();
        assert_eq!(filled, Filled { changed: 1, waiting: 0, retry: 0 });
    }
}
