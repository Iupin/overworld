//! Making what the library lacks for clips a rescan added (or that FFmpeg was missing for):
//! thumbnails, durations and track lists. Each clip is tried once per run of the app, so a
//! file FFmpeg cannot read is not read again at every rescan (they run on every window focus).

use std::collections::HashSet;
use std::path::PathBuf;

use super::db::Library;
use super::rescan::FileProbe;
use crate::error::Result;
use crate::types::Clip;

/// For each clip lacking a thumbnail or duration and not in `tried`: `make` gives what it can
/// (a probe when the duration or tracks are missing, a thumbnail when that is missing), and
/// the clip gets what it lacked. Returns how many clips changed. `make` gets the clip and
/// whether it needs a probe.
pub fn fill_missing(
    library: &Library,
    tried: &mut HashSet<i64>,
    mut make: impl FnMut(&Clip, bool) -> Option<(FileProbe, Option<PathBuf>)>,
) -> Result<usize> {
    let mut changed = 0;
    for clip in library.clips_missing_media()? {
        if !tried.insert(clip.id) || !clip.path.is_file() {
            continue;
        }
        let needs_probe = clip.duration_ms == 0 || clip.tracks.is_empty();
        // `None`: FFmpeg went away; the clip is tried again later.
        let Some((probe, thumbnail)) = make(&clip, needs_probe) else {
            tried.remove(&clip.id);
            return Ok(changed);
        };
        if library.fill_missing_media(clip.id, probe.duration_ms, &probe.track_titles, thumbnail.as_deref())? {
            changed += 1;
        }
    }
    Ok(changed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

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
        assert_eq!(fill_missing(&lib, &mut tried, &mut make).unwrap(), 1);
        let good = lib.list_clips().unwrap().into_iter().find(|c| c.name == "good").unwrap();
        assert_eq!(good.thumbnail_path, Some(thumb.clone()));
        // The next rescan's fill does not read the failing file again.
        assert_eq!(fill_missing(&lib, &mut tried, &mut make).unwrap(), 0);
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
        assert_eq!(fill_missing(&lib, &mut tried, |_, _| None).unwrap(), 0);
        assert!(tried.is_empty());
        let mut asked_probe = false;
        let n = fill_missing(&lib, &mut tried, |_, probe| {
            asked_probe = probe;
            Some((FileProbe { duration_ms: Some(1000), track_titles: Vec::new() }, None))
        })
        .unwrap();
        assert_eq!(n, 1);
        assert!(asked_probe);
        assert_eq!(lib.list_clips().unwrap()[0].duration_ms, 1000);
    }
}
