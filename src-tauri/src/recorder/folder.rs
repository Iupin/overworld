//! The buffer folder: reading the segment lists, numbering and trimming segment files.
//!
//! An epoch's folder holds `v_NNNNNN.ts` and `a_NNNNNN.ts` segments, one video list per
//! video run (`video-<start number>.csv`, because ffmpeg starts a run's list afresh) and
//! one `audio.csv`.

use std::path::{Path, PathBuf};

use super::buffer::{parse_segment_list, select_tail, Segment};

/// The audio segment list in a buffer folder.
pub(crate) const AUDIO_LIST: &str = "audio.csv";
/// Prefix of the per-run video segment lists: `video-<start number>.csv`.
const VIDEO_LIST_PREFIX: &str = "video-";
/// The complete lines of a csv list file (ffmpeg may be writing the next one); empty if
/// the file is missing or unreadable.
fn complete_lines(path: &Path) -> String {
    let Ok(mut text) = std::fs::read_to_string(path) else {
        return String::new();
    };
    text.truncate(text.rfind('\n').map_or(0, |end| end + 1));
    text
}

/// The segments of a csv list file, complete lines only.
pub(crate) fn read_list(path: &Path) -> Vec<Segment> {
    parse_segment_list(&complete_lines(path))
}

/// `video-<n>.csv` -> `n`.
fn video_list_number(name: &str) -> Option<u64> {
    name.strip_prefix(VIDEO_LIST_PREFIX)?
        .strip_suffix(".csv")?
        .parse()
        .ok()
}

/// The per-run video lists in `dir`, oldest run first, with their run's start number.
pub(crate) fn video_lists(dir: &Path) -> Vec<(u64, PathBuf)> {
    let mut lists: Vec<(u64, PathBuf)> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| Some((video_list_number(e.file_name().to_str()?)?, e.path())))
        .collect();
    lists.sort();
    lists
}

/// Every listed video segment of every run, in time order, with full paths.
pub(crate) fn video_segments(dir: &Path) -> Vec<Segment> {
    // Parsed as one list so a later run's first line is repaired against the run before.
    let text: String = video_lists(dir)
        .iter()
        .map(|(_, path)| complete_lines(path))
        .collect();
    with_dir(dir, parse_segment_list(&text))
}

/// The listed audio segments, with full paths.
pub(crate) fn audio_segments(dir: &Path) -> Vec<Segment> {
    with_dir(dir, read_list(&dir.join(AUDIO_LIST)))
}

fn with_dir(dir: &Path, segments: Vec<Segment>) -> Vec<Segment> {
    segments
        .into_iter()
        .map(|s| Segment {
            file: dir.join(s.file.file_name().unwrap_or(s.file.as_os_str())),
            ..s
        })
        .collect()
}

/// Every `<prefix>NNNNNN.ts` in `dir` numbered below the first of the segments needed for
/// the last `keep` seconds (listed or not: partial segments of killed runs go too), for the
/// caller to delete. None while nothing is listed.
pub(crate) fn trim_victims(
    dir: &Path,
    prefix: &str,
    segments: &[Segment],
    keep: u32,
) -> Vec<PathBuf> {
    let Some(first_kept) = select_tail(segments, keep)
        .first()
        .and_then(|s| segment_number(&s.file, prefix))
    else {
        return Vec::new();
    };
    numbered_files(dir, prefix)
        .into_iter()
        .filter(|(number, _)| *number < first_kept)
        .map(|(_, path)| path)
        .collect()
}

fn segment_number(path: &Path, prefix: &str) -> Option<u64> {
    let name = path.file_name()?.to_str()?;
    name.strip_prefix(prefix)?.strip_suffix(".ts")?.parse().ok()
}

pub(crate) fn numbered_files(dir: &Path, prefix: &str) -> Vec<(u64, PathBuf)> {
    std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| Some((segment_number(&e.path(), prefix)?, e.path())))
        .collect()
}

/// One above the highest `<prefix>NNNNNN.ts` number in `dir` (0 if none), so a restarted
/// process never overwrites a segment, listed or not.
pub(crate) fn next_number(dir: &Path, prefix: &str) -> u64 {
    numbered_files(dir, prefix)
        .iter()
        .map(|(n, _)| n + 1)
        .max()
        .unwrap_or(0)
}

/// How long [`remove_dir_patiently`] keeps retrying (a file may be briefly held open).
const DELETE_RETRY: std::time::Duration = std::time::Duration::from_secs(2);

/// Deletes `dir` and its contents, retrying for up to [`DELETE_RETRY`].
pub(crate) fn remove_dir_patiently(dir: &Path) {
    let deadline = std::time::Instant::now() + DELETE_RETRY;
    while dir.exists()
        && std::fs::remove_dir_all(dir).is_err()
        && std::time::Instant::now() < deadline
    {
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
}

/// Deletes the folders on a short-lived thread (inline if it cannot be started), so no
/// caller, and never the session thread, spends long in `remove_dir_all`. Whatever
/// survives is removed with its session folder, or by the startup cleanup.
pub(crate) fn delete_in_background(dirs: Vec<PathBuf>) {
    if dirs.is_empty() {
        return;
    }
    let work = dirs.clone();
    let spawned = std::thread::Builder::new()
        .name("overworld-buffer-delete".into())
        .spawn(move || work.iter().for_each(|dir| remove_dir_patiently(dir)));
    if spawned.is_err() {
        dirs.iter().for_each(|dir| remove_dir_patiently(dir));
    }
}

pub(crate) fn video_list_name(start_number: u64) -> String {
    format!("{VIDEO_LIST_PREFIX}{start_number:06}.csv")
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
    fn read_list_ignores_an_unfinished_last_line() {
        let dir = tempfile::tempdir().unwrap();
        let list = dir.path().join("video-000000.csv");
        std::fs::write(
            &list,
            "v_000000.ts,0.000000,1.5\nv_000001.ts,1.5,2.5\nv_000002.ts,2.5,3.",
        )
        .unwrap();
        let segs = read_list(&list);
        assert_eq!(segs.len(), 2);
        assert!(read_list(&dir.path().join("missing.csv")).is_empty());
    }

    #[test]
    fn video_segments_join_the_runs_in_start_number_order() {
        let dir = tempfile::tempdir().unwrap();
        // Run 1000 (after a restart) sorts after run 2 numerically, not by name.
        std::fs::write(
            dir.path().join("video-1000.csv"),
            "v_001000.ts,0.000000,9.0\nv_001001.ts,9.0,10.0\n",
        )
        .unwrap();
        std::fs::write(
            dir.path().join("video-2.csv"),
            "v_000002.ts,0.000000,3.5\nv_000003.ts,3.5,4.5\n",
        )
        .unwrap();
        std::fs::write(dir.path().join("audio.csv"), "a_000000.ts,0.000000,1.0\n").unwrap();
        let segs = video_segments(dir.path());
        let names: Vec<_> = segs
            .iter()
            .map(|s| s.file.file_name().unwrap().to_str().unwrap())
            .collect();
        assert_eq!(
            names,
            ["v_000002.ts", "v_000003.ts", "v_001000.ts", "v_001001.ts"]
        );
        assert_eq!(segs[0].file, dir.path().join("v_000002.ts"));
        assert_eq!((segs[0].start, segs[2].start), (2.5, 8.0));
        // A repaired first line is clamped at the end of the run before.
        std::fs::write(
            dir.path().join("video-1000.csv"),
            "v_001000.ts,0.000000,5.0\n",
        )
        .unwrap();
        assert_eq!(video_segments(dir.path())[2].start, 4.5);
        assert_eq!(audio_segments(dir.path()).len(), 1);
    }

    #[test]
    fn video_lists_take_only_run_lists_in_numeric_order() {
        let dir = tempfile::tempdir().unwrap();
        for name in [
            "video-000010.csv",
            "video-2.csv",
            "video.csv",
            "video-x.csv",
            "audio.csv",
            "video-000003.txt",
        ] {
            std::fs::write(dir.path().join(name), b"").unwrap();
        }
        let numbers: Vec<u64> = video_lists(dir.path())
            .into_iter()
            .map(|(n, _)| n)
            .collect();
        assert_eq!(numbers, [2, 10]);
        assert_eq!(video_list_name(7), "video-000007.csv");
        assert!(video_lists(&dir.path().join("missing")).is_empty());
    }

    #[test]
    fn next_number_is_above_every_segment_file() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(next_number(dir.path(), "v_"), 0);
        for name in [
            "v_000003.ts",
            "v_000010.ts",
            "a_000099.ts",
            "video-000003.csv",
        ] {
            std::fs::write(dir.path().join(name), b"").unwrap();
        }
        assert_eq!(next_number(dir.path(), "v_"), 11);
        assert_eq!(next_number(dir.path(), "a_"), 100);
    }

    #[test]
    fn trim_deletes_older_files_including_unlisted_partials() {
        let dir = tempfile::tempdir().unwrap();
        for n in 0..8 {
            std::fs::write(dir.path().join(format!("v_{n:06}.ts")), b"").unwrap();
        }
        // v_3 is an unlisted partial segment of a killed run.
        let listed: Vec<Segment> = [0, 1, 2, 4, 5, 6, 7]
            .iter()
            .map(|&n| seg(&format!("v_{n:06}.ts"), n as f64, n as f64 + 1.0))
            .collect();
        for victim in trim_victims(dir.path(), "v_", &listed, 2) {
            std::fs::remove_file(victim).unwrap();
        }
        let mut left: Vec<u64> = numbered_files(dir.path(), "v_")
            .into_iter()
            .map(|(n, _)| n)
            .collect();
        left.sort();
        assert_eq!(left, [6, 7]);
        assert!(trim_victims(dir.path(), "v_", &[], 2).is_empty());
        assert_eq!(
            numbered_files(dir.path(), "v_").len(),
            2,
            "nothing listed: nothing deleted"
        );
    }
}
