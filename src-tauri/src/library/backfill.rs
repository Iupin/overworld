//! Making what the library lacks for clips a rescan added (or that FFmpeg was missing for):
//! thumbnails, durations and track lists. Each clip is tried once per run of the app, so a
//! file FFmpeg cannot read is not read again at every rescan (they run on every window focus).

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{Duration, SystemTime};

use super::db::Library;
use super::rescan::FileProbe;
use crate::error::Result;
use crate::types::Clip;

/// A file modified more recently than this is probably still being written (copied in by
/// hand, or an import's copy): it is left for a later round, not marked as tried.
pub const SETTLE: Duration = Duration::from_secs(60);

/// For each clip lacking a thumbnail or duration and not in `tried`: `make` gives what it can
/// (a probe when the duration or tracks are missing, a thumbnail when that is missing), and
/// the clip gets what it lacked. `make` gets the clip and whether it needs a probe. A file
/// modified within [`SETTLE`] of `now` is skipped and not marked (counted as waiting).
pub fn fill_missing(
    library: &Library,
    tried: &mut HashSet<i64>,
    now: SystemTime,
    mut make: impl FnMut(&Clip, bool) -> Option<(FileProbe, Option<PathBuf>)>,
) -> Result<Filled> {
    let mut filled = Filled::default();
    for clip in library.clips_missing_media()? {
        let Ok(meta) = std::fs::metadata(&clip.path) else { continue };
        let settled = meta.modified().is_ok_and(|m| settled_at(m, now));
        if !meta.is_file() || tried.contains(&clip.id) {
            continue;
        }
        if !settled {
            filled.waiting += 1;
            continue;
        }
        tried.insert(clip.id);
        let needs_probe = clip.duration_ms == 0 || clip.tracks.is_empty();
        // `None`: FFmpeg went away; the clip is tried again later.
        let Some((probe, thumbnail)) = make(&clip, needs_probe) else {
            tried.remove(&clip.id);
            return Ok(filled);
        };
        if library.fill_missing_media(clip.id, probe.duration_ms, &probe.track_titles, thumbnail.as_deref())? {
            filled.changed += 1;
        }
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
    fn a_rescanned_clip_gets_its_thumbnail_and_a_failing_one_is_tried_once() {
        let dir = tempfile::tempdir().unwrap();
        let lib = Library::open_in_memory().unwrap();
        let game = dir.path().join("Ember Run");
        fs::create_dir_all(&game).unwrap();
        fs::write(game.join("good.mp4"), b"x").unwrap();
        fs::write(game.join("bad.mp4"), b"x").unwrap();
        assert!(lib.rescan(dir.path(), |_| Some(5000)).unwrap());
        assert_eq!(lib.clips_missing_media().unwrap().len(), 2, "a rescan makes no thumbnails");

        let mut tried = HashSet::new();
        let mut calls = Vec::new();
        let thumb = dir.path().join("good.jpg");
        let mut make = |clip: &Clip, _: bool| {
            calls.push(clip.name.clone());
            let thumbnail = (clip.name == "good").then(|| thumb.clone());
            Some((FileProbe::default(), thumbnail))
        };
        assert_eq!(fill_missing(&lib, &mut tried, far(), &mut make).unwrap().changed, 1);
        let good = lib.list_clips().unwrap().into_iter().find(|c| c.name == "good").unwrap();
        assert_eq!(good.thumbnail_path, Some(thumb.clone()));
        // The next rescan's fill does not read the failing file again.
        assert_eq!(fill_missing(&lib, &mut tried, far(), &mut make).unwrap().changed, 0);
        calls.sort();
        assert_eq!(calls, ["bad", "good"]);
    }

    #[test]
    fn without_ffmpeg_nothing_is_marked_as_tried() {
        let dir = tempfile::tempdir().unwrap();
        let lib = Library::open_in_memory().unwrap();
        fs::create_dir_all(dir.path().join("G")).unwrap();
        fs::write(dir.path().join("G").join("a.mp4"), b"x").unwrap();
        lib.rescan(dir.path(), |_| None).unwrap();
        let mut tried = HashSet::new();
        assert_eq!(fill_missing(&lib, &mut tried, far(), |_, _| None).unwrap().changed, 0);
        assert!(tried.is_empty());
        let mut asked_probe = false;
        let n = fill_missing(&lib, &mut tried, far(), |_, probe| {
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
        let mut tried = HashSet::new();
        let mut calls = 0;
        let thumb = dir.path().join("a.jpg");
        let mut make = |_: &Clip, _: bool| {
            calls += 1;
            Some((FileProbe::default(), Some(thumb.clone())))
        };
        // Just written: not tried, not marked.
        assert_eq!(fill_missing(&lib, &mut tried, SystemTime::now(), &mut make).unwrap().changed, 0);
        assert!(tried.is_empty());
        // A minute later it is.
        let later = SystemTime::now() + std::time::Duration::from_secs(120);
        assert_eq!(fill_missing(&lib, &mut tried, later, &mut make).unwrap().changed, 1);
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
        let mut tried = HashSet::new();
        let thumb = dir.path().join("a.jpg");
        let filled = fill_missing(&lib, &mut tried, now, |_, _| Some((FileProbe::default(), Some(thumb.clone())))).unwrap();
        assert_eq!(filled, Filled { changed: 1, waiting: 0 });
    }
}
