//! The job with fake FFmpeg runs and a fake replace (the real ones: `ffmpeg_tests`).

use std::cell::{Cell, RefCell};
use std::os::windows::process::ExitStatusExt;
use std::path::Path;
use std::process::ExitStatus;
use std::sync::atomic::AtomicBool;
use std::sync::{Mutex, MutexGuard};
use std::time::Duration;

use super::*;
use crate::editor::probe::{Fps, Probed};
use crate::library::db::tests::new_clip;
use crate::recorder::child::RunOutput;
use crate::types::ClipTrack;

struct Fake {
    library: Library,
    titles: Vec<String>,
    /// Integrated loudness the measuring pass reports for the clip, then for the result.
    before: f64,
    after: f64,
    busy: Option<String>,
    no_ffmpeg: bool,
    gate: Mutex<()>,
    gate_taken: bool,
    /// Whether the setting is on.
    setting_on: bool,
    /// Free bytes on the clip's drive (`None`: unknown).
    free: Option<u64>,
    /// The OS error the check that the clip can be replaced fails with, if any.
    in_use: Option<i32>,
    /// The OS error the replace fails with, if any.
    replace_error: Cell<Option<i32>>,
    flushes: Cell<u32>,
    /// Whether the result had been flushed when the library gate was taken.
    flushed_at_gate: Cell<Option<bool>>,
    /// Rewrites the clip while the mix is being written (another change got in first).
    touch_clip_while_writing: bool,
    cancel_while_writing: bool,
    /// The clip cannot be read (FFmpeg's measuring run fails).
    unreadable: bool,
    runs: RefCell<Vec<String>>,
    replaced: Cell<u32>,
}

fn fake(dir: &Path, tracks: &[&str]) -> (Fake, Clip) {
    let library = Library::open_in_memory().unwrap();
    let mut c = new_clip(dir, "a", 7);
    c.tracks = tracks
        .iter()
        .zip(1u32..)
        .map(|(l, index)| ClipTrack { index, label: l.to_string(), in_mix: true })
        .collect();
    let clip = library.add_clip(c).unwrap();
    let mut titles = vec!["Mix".to_string()];
    titles.extend(tracks.iter().map(|t| t.to_string()));
    let fake = Fake {
        library,
        titles,
        before: -31.0,
        after: -23.0,
        busy: None,
        no_ffmpeg: false,
        gate: Mutex::new(()),
        gate_taken: false,
        setting_on: true,
        free: Some(u64::MAX),
        in_use: None,
        replace_error: Cell::new(None),
        flushes: Cell::new(0),
        flushed_at_gate: Cell::new(None),
        touch_clip_while_writing: false,
        cancel_while_writing: false,
        unreadable: false,
        runs: RefCell::new(Vec::new()),
        replaced: Cell::new(0),
    };
    (fake, clip)
}

struct FakeTools<'a>(&'a Fake);

/// What the fake FFmpeg writes: a finished MP4 layout (see `layout`).
fn normalised() -> Vec<u8> {
    crate::loudness::layout::sample::file(0, 100)
}

fn summary(i: f64) -> String {
    format!("Summary:\n  Integrated loudness:\n    I: {i:.1} LUFS\n  True peak:\n    Peak: -12.0 dBFS\n")
}

impl Tools for FakeTools<'_> {
    fn probe(&self, _file: &Path) -> Result<Probed> {
        Ok(Probed {
            duration_s: 30.0,
            video: Some((1280, 720, Fps { num: 30, den: 1 })),
            audio_titles: self.0.titles.clone(),
        })
    }

    fn run(&self, args: &[String], cancel: &AtomicBool) -> Result<RunOutput> {
        let joined = args.join(" ");
        self.0.runs.borrow_mut().push(joined.clone());
        if self.0.unreadable && joined.contains("ebur128") {
            return Ok(RunOutput { status: ExitStatus::from_raw(1), stderr: "Permission denied".into() });
        }
        let stderr = if joined.contains("ebur128") {
            // The clip measures `before`, the written temporary file `after` (whole or a window).
            summary(if joined.contains(".overworld-loudness-") { self.0.after } else { self.0.before })
        } else if joined.contains("streamhash") {
            // The copied streams' ends: the same in the clip and the result.
            let maps = args.iter().filter(|a| *a == "-map").count();
            (0..maps).map(|s| format!("{s}, 100, {}\n", "ab".repeat(16))).collect()
        } else {
            // Writing: the last argument is the temporary file.
            let out = args.last().unwrap();
            std::fs::write(out, normalised()).unwrap();
            if self.0.touch_clip_while_writing {
                let clip = self.0.library.list_clips().unwrap()[0].path.clone();
                std::fs::write(clip, b"changed by a trim").unwrap();
            }
            if self.0.cancel_while_writing {
                cancel.store(true, Ordering::SeqCst);
            }
            String::new()
        };
        Ok(RunOutput { status: ExitStatus::from_raw(0), stderr })
    }
}

impl JobTools for FakeTools<'_> {
    fn replaceable(&self, _clip: &Path) -> std::io::Result<()> {
        match self.0.in_use {
            Some(code) => Err(std::io::Error::from_raw_os_error(code)),
            None => Ok(()),
        }
    }
    fn flush(&self, temp: &Path) -> std::io::Result<()> {
        assert!(temp.exists());
        self.0.flushes.set(self.0.flushes.get() + 1);
        Ok(())
    }
    fn replace(&self, temp: &Path, clip: &Path) -> std::io::Result<()> {
        self.0.replaced.set(self.0.replaced.get() + 1);
        match self.0.replace_error.get() {
            Some(code) => Err(std::io::Error::from_raw_os_error(code)),
            None => std::fs::rename(temp, clip),
        }
    }
}

impl Host for Fake {
    fn library(&self) -> &Library {
        &self.library
    }
    fn busy(&self, _clip: &Clip, _released: bool) -> Option<String> {
        self.busy.clone()
    }
    fn setting_on(&self) -> bool {
        self.setting_on
    }
    fn free_space(&self, _dir: &Path) -> Option<u64> {
        self.free
    }
    fn tools(&self) -> Result<Box<dyn JobTools + '_>> {
        if self.no_ffmpeg {
            return Err(AppError::FfmpegMissing("FFmpeg is needed".into()));
        }
        Ok(Box::new(FakeTools(self)))
    }
    fn gate(&self) -> Option<MutexGuard<'_, ()>> {
        self.flushed_at_gate.set(Some(self.flushes.get() > 0));
        (!self.gate_taken).then(|| self.gate.lock().unwrap())
    }
}

fn request(clip: &Clip) -> Request {
    Request { clip_id: clip.id, asked: false, released: false }
}

fn go(fake: &Fake, clip: &Clip) -> Outcome {
    run(fake, &request(clip), None, &AtomicBool::new(false))
}

/// The deferral, or a panic naming what happened instead.
fn deferred(outcome: Outcome) -> Deferral {
    match outcome {
        Outcome::Deferred(d) => d,
        other => panic!("not deferred: {other:?}"),
    }
}

/// Files in the clip's folder other than the clip (temporary files left behind).
fn leftovers(clip: &Clip) -> Vec<String> {
    std::fs::read_dir(clip.path.parent().unwrap())
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|n| *n != "a.mp4")
        .collect()
}

#[test]
fn a_quiet_clip_is_replaced_and_marked_with_its_loudness() {
    let dir = tempfile::tempdir().unwrap();
    let (fake, clip) = fake(dir.path(), &["Game", "Microphone"]);
    let Outcome::Done(done) = go(&fake, &clip) else { panic!("not done") };
    assert_eq!(std::fs::read(&clip.path).unwrap(), normalised());
    assert_eq!(done.loudness, Some(ClipLoudness { before_lufs: Some(-31.0), after_lufs: Some(-23.0) }));
    assert_eq!(done.size_bytes, normalised().len() as i64, "the new file's size");
    assert_eq!((done.created_at, done.duration_ms, done.name.clone()), (7, clip.duration_ms, clip.name.clone()));
    assert_eq!(fake.library.get(clip.id).unwrap(), done);
    assert!(leftovers(&clip).is_empty(), "{:?}", leftovers(&clip));
    let runs = fake.runs.borrow();
    // Measure, write, then the checks: both ends of the copied streams in the clip and the
    // result, and a window of each (the gain is exact, so the whole result is not measured
    // again).
    assert_eq!(runs.len(), 8, "{runs:#?}");
    assert!(runs[1].contains("[0:a:1][0:a:2]amix") && runs[1].contains("volume=8.00dB[mix]"), "{}", runs[1]);
    assert!(runs[1].contains(".overworld-loudness-"), "the temp file's kind: {}", runs[1]);
    assert!(runs[2..6].iter().all(|r| r.contains("streamhash")), "{runs:#?}");
    assert!(runs[6].contains("-ss 12.000 -t 6.000") && runs[7].contains("-ss 12.000 -t 6.000"), "{runs:#?}");
    assert_eq!(fake.flushed_at_gate.get(), Some(true), "the result is flushed before the library gate");
}

#[test]
fn a_clip_on_target_is_marked_without_rewriting_it() {
    let dir = tempfile::tempdir().unwrap();
    let (mut fake, clip) = fake(dir.path(), &["Game"]);
    fake.before = -23.3;
    let Outcome::Done(done) = go(&fake, &clip) else { panic!("not done") };
    assert_eq!(std::fs::read(&clip.path).unwrap(), b"video");
    assert_eq!(fake.replaced.get(), 0);
    assert_eq!(done.loudness, Some(ClipLoudness { before_lufs: Some(-23.3), after_lufs: Some(-23.3) }));
    assert_eq!(done.size_bytes, clip.size_bytes);
}

#[test]
fn an_imported_clip_has_its_only_track_normalised() {
    let dir = tempfile::tempdir().unwrap();
    let (mut fake, clip) = fake(dir.path(), &[]);
    fake.titles = vec!["All Audio".into()];
    assert!(matches!(go(&fake, &clip), Outcome::Done(_)));
    let runs = fake.runs.borrow();
    assert!(runs[1].contains("[0:a:0]anull,volume=8.00dB[mix]") && runs[1].contains("handler_name=All Audio"), "{}", runs[1]);
}

#[test]
fn a_clip_without_sound_is_marked_as_having_none() {
    let dir = tempfile::tempdir().unwrap();
    let (mut fake, clip) = fake(dir.path(), &[]);
    fake.titles = vec![];
    let Outcome::Done(done) = go(&fake, &clip) else { panic!("not done") };
    assert_eq!(done.loudness, Some(ClipLoudness { before_lufs: None, after_lufs: None }));
    assert!(fake.runs.borrow().is_empty());
}

#[test]
fn a_clip_in_use_is_deferred_once_measured_and_before_anything_is_written() {
    let dir = tempfile::tempdir().unwrap();
    let (mut fake, clip) = fake(dir.path(), &["Game"]);
    fake.in_use = Some(32); // ERROR_SHARING_VIOLATION
    let d = deferred(go(&fake, &clip));
    assert_eq!(d.kind, WaitKind::InUse);
    assert_eq!(d.user_message(), IN_USE_MESSAGE);
    assert!(d.kept.is_none());
    assert_eq!(fake.runs.borrow().len(), 1, "only the measurement: {:?}", fake.runs.borrow());
    assert_eq!(std::fs::read(&clip.path).unwrap(), b"video");
    assert!(leftovers(&clip).is_empty(), "{:?}", leftovers(&clip));
}

#[test]
fn a_clip_another_program_holds_without_sharing_waits_instead_of_failing() {
    // Measuring first (N6) reads the clip: a program that shares nothing makes that read fail.
    let dir = tempfile::tempdir().unwrap();
    let (mut fake, clip) = fake(dir.path(), &["Game"]);
    fake.unreadable = true;
    fake.in_use = Some(32);
    assert_eq!(deferred(go(&fake, &clip)).kind, WaitKind::InUse);
    // Unreadable for another reason: a failure.
    fake.in_use = None;
    assert!(matches!(go(&fake, &clip), Outcome::Failed(e) if e.message().contains("could not measure")));
    assert!(leftovers(&clip).is_empty());
}

#[test]
fn a_drive_without_room_for_the_copy_defers_before_anything_is_written() {
    let dir = tempfile::tempdir().unwrap();
    let (mut fake, clip) = fake(dir.path(), &["Game"]);
    let size = std::fs::metadata(&clip.path).unwrap().len();
    fake.free = Some(size + SPACE_MARGIN - 1);
    let d = deferred(go(&fake, &clip));
    assert_eq!(d.kind, WaitKind::NoSpace);
    assert!(d.user_message().contains("not enough free space"), "{}", d.user_message());
    assert_eq!(fake.runs.borrow().len(), 1, "only the measurement");
    assert!(leftovers(&clip).is_empty());
    // Free space that cannot be read counts as too little (N5).
    fake.free = None;
    let d = deferred(go(&fake, &clip));
    assert_eq!((d.kind, d.user_message()), (WaitKind::NoSpace, SPACE_UNKNOWN_MESSAGE.to_string()));
    assert!(leftovers(&clip).is_empty());
    // Exactly the clip's size and the margin: it goes ahead.
    fake.free = Some(size + SPACE_MARGIN);
    assert!(matches!(go(&fake, &clip), Outcome::Done(_)));
}

#[test]
fn a_refused_replace_keeps_the_verified_result_and_the_retry_only_replaces() {
    let dir = tempfile::tempdir().unwrap();
    let (fake, clip) = fake(dir.path(), &["Game"]);
    fake.replace_error.set(Some(32)); // another program opened the clip meanwhile
    let d = deferred(go(&fake, &clip));
    assert_eq!(d.kind, WaitKind::InUse);
    let kept = d.kept.expect("the verified result is kept");
    assert!(kept.path().exists());
    assert_eq!(std::fs::read(&clip.path).unwrap(), b"video", "the original is intact");
    assert_eq!(fake.library.get(clip.id).unwrap().loudness, None);
    let runs = fake.runs.borrow().len();
    // The program let go: only the replace is done.
    fake.replace_error.set(None);
    let Outcome::Done(done) = run(&fake, &request(&clip), Some(kept), &AtomicBool::new(false)) else { panic!("not done") };
    assert_eq!(fake.runs.borrow().len(), runs, "FFmpeg ran again");
    assert_eq!(std::fs::read(&clip.path).unwrap(), normalised());
    assert_eq!(done.loudness, Some(ClipLoudness { before_lufs: Some(-31.0), after_lufs: Some(-23.0) }));
    assert!(leftovers(&clip).is_empty(), "{:?}", leftovers(&clip));
}

#[test]
fn a_kept_result_is_removed_when_dropped_or_when_the_clip_changed_since() {
    let dir = tempfile::tempdir().unwrap();
    let (fake, clip) = fake(dir.path(), &["Game"]);
    fake.replace_error.set(Some(32));
    let kept = deferred(go(&fake, &clip)).kept.unwrap();
    let file = kept.path().to_path_buf();
    drop(kept);
    assert!(!file.exists(), "a dropped job leaves its result behind");
    // Kept, then the clip is trimmed: the stale result goes and the job is done again.
    let kept = deferred(go(&fake, &clip)).kept.unwrap();
    let file = kept.path().to_path_buf();
    std::fs::write(&clip.path, b"trimmed").unwrap();
    fake.replace_error.set(None);
    let runs = fake.runs.borrow().len();
    assert!(matches!(run(&fake, &request(&clip), Some(kept), &AtomicBool::new(false)), Outcome::Done(_)));
    assert!(fake.runs.borrow().len() > runs, "the job was not done again");
    assert!(!file.exists());
    assert!(leftovers(&clip).is_empty(), "{:?}", leftovers(&clip));
}

#[test]
fn a_clip_that_needs_no_write_is_recorded_even_while_in_use_or_short_of_space() {
    // N6: nothing would change, so nothing waits for the clip to be replaceable or for room.
    let dir = tempfile::tempdir().unwrap();
    for on_target in [-23.3, -60.0] {
        let (mut fake, clip) = fake(dir.path(), &["Game"]);
        fake.before = on_target;
        fake.in_use = Some(32);
        fake.free = None;
        let Outcome::Done(done) = go(&fake, &clip) else { panic!("not done") };
        assert_eq!(done.loudness, Some(ClipLoudness { before_lufs: Some(on_target), after_lufs: Some(on_target) }));
        assert_eq!((fake.runs.borrow().len(), fake.replaced.get()), (1, 0));
        assert_eq!(std::fs::read(&clip.path).unwrap(), b"video");
        fake.library.delete_clip_with(clip.id, |_| Ok(())).unwrap();
    }
}

#[test]
fn the_free_space_rule_leaves_the_margin_and_refuses_when_unknown() {
    assert_eq!(space_shortfall(Some(10 + SPACE_MARGIN), 10), None);
    assert!(space_shortfall(Some(9 + SPACE_MARGIN), 10).unwrap().contains("not enough free space"));
    assert_eq!(space_shortfall(None, 10).as_deref(), Some(SPACE_UNKNOWN_MESSAGE));
}

#[test]
fn a_saved_clip_is_skipped_once_the_setting_is_off_but_one_asked_for_runs() {
    let dir = tempfile::tempdir().unwrap();
    let (mut fake, clip) = fake(dir.path(), &["Game"]);
    fake.setting_on = false;
    assert!(matches!(go(&fake, &clip), Outcome::Skipped));
    assert!(fake.runs.borrow().is_empty());
    let asked = Request { asked: true, ..request(&clip) };
    assert!(matches!(run(&fake, &asked, None, &AtomicBool::new(false)), Outcome::Done(_)));
}

#[test]
fn the_replace_check_is_refused_exactly_while_another_program_forbids_replacing() {
    use std::os::windows::fs::OpenOptionsExt;
    let dir = tempfile::tempdir().unwrap();
    let clip = dir.path().join("a.mp4");
    std::fs::write(&clip, b"video").unwrap();
    assert!(replaceable(&clip).is_ok());
    {
        // A player that reads it and lets it be renamed or deleted: no obstacle.
        let _shared = std::fs::OpenOptions::new().read(true).share_mode(0x1 | 0x4).open(&clip).unwrap();
        assert!(replaceable(&clip).is_ok());
    }
    {
        // A program that does not: refused as "briefly locked" (worth retrying later).
        let _held = std::fs::OpenOptions::new().read(true).share_mode(0x1).open(&clip).unwrap();
        let e = replaceable(&clip).unwrap_err();
        assert!(crate::trim::briefly_locked(&e), "{e:?}");
        let begun = std::time::Instant::now();
        assert!(wait_replaceable(&clip, Duration::from_millis(300)).is_err());
        assert!(begun.elapsed() >= Duration::from_millis(300));
    }
    // The check itself did not stop the replace.
    std::fs::write(dir.path().join("t"), b"new").unwrap();
    crate::trim::replace_file(&dir.path().join("t"), &clip).unwrap();
    assert_eq!(std::fs::read(&clip).unwrap(), b"new");
}

#[test]
fn a_replace_that_fails_for_good_fails_and_keeps_the_original() {
    let dir = tempfile::tempdir().unwrap();
    let (fake, clip) = fake(dir.path(), &["Game"]);
    fake.replace_error.set(Some(112)); // ERROR_DISK_FULL
    let Outcome::Failed(e) = go(&fake, &clip) else { panic!("not failed") };
    assert!(e.message().contains("the clip was not changed"), "{e}");
    assert_eq!(std::fs::read(&clip.path).unwrap(), b"video");
    assert_eq!(fake.library.get(clip.id).unwrap(), clip);
    assert!(leftovers(&clip).is_empty(), "{:?}", leftovers(&clip));
}

#[test]
fn a_clip_changed_meanwhile_is_deferred_and_not_overwritten() {
    let dir = tempfile::tempdir().unwrap();
    let (mut fake, clip) = fake(dir.path(), &["Game"]);
    fake.touch_clip_while_writing = true;
    assert!(matches!(go(&fake, &clip), Outcome::Deferred(d) if d.why.contains("changed") && d.kept.is_none()));
    assert_eq!(std::fs::read(&clip.path).unwrap(), b"changed by a trim");
    assert_eq!(fake.replaced.get(), 0);
    assert!(leftovers(&clip).is_empty());
}

#[test]
fn a_mix_changed_meanwhile_is_deferred() {
    let dir = tempfile::tempdir().unwrap();
    let (fake, clip) = fake(dir.path(), &["Game", "Microphone"]);
    // The switches changed the mix after the job read the clip (the file is the same here).
    let mut stale = request(&clip);
    stale.clip_id = clip.id;
    fake.library.set_mix(clip.id, &[1], |_, _, _| Ok(None)).unwrap();
    // The job reads the row afresh, so it is consistent; but a change between its read and
    // its put-in-place is caught by comparing the rows:
    let changed = Clip { tracks: vec![], ..clip.clone() };
    let before = stamp(&clip.path).unwrap();
    let outcome = put_in_place(&fake, &FakeTools(&fake), &changed, before, None, ClipLoudness { before_lufs: None, after_lufs: None }, false);
    assert!(matches!(outcome, Outcome::Deferred(d) if d.why.contains("changed")));
    assert!(matches!(run(&fake, &stale, None, &AtomicBool::new(false)), Outcome::Done(_)));
}

#[test]
fn a_busy_clip_is_deferred_before_anything_runs() {
    let dir = tempfile::tempdir().unwrap();
    let (mut fake, clip) = fake(dir.path(), &["Game"]);
    fake.busy = Some("open in the player".into());
    assert!(matches!(go(&fake, &clip), Outcome::Deferred(d) if d.why == "open in the player" && d.kind == WaitKind::Busy));
    assert!(fake.runs.borrow().is_empty());
    let (mut fake, clip) = self::fake(dir.path(), &["Game"]);
    fake.no_ffmpeg = true;
    assert!(matches!(go(&fake, &clip), Outcome::Deferred(_)));
}

#[test]
fn a_taken_library_gate_defers_and_leaves_no_temporary_file() {
    let dir = tempfile::tempdir().unwrap();
    let (mut fake, clip) = fake(dir.path(), &["Game"]);
    fake.gate_taken = true;
    assert!(matches!(go(&fake, &clip), Outcome::Deferred(d) if d.why.contains("busy")));
    assert_eq!(std::fs::read(&clip.path).unwrap(), b"video");
    assert!(leftovers(&clip).is_empty());
}

#[test]
fn a_cancel_abandons_the_job_and_its_temporary_file() {
    let dir = tempfile::tempdir().unwrap();
    let (mut fake, clip) = fake(dir.path(), &["Game"]);
    fake.cancel_while_writing = true;
    assert!(matches!(go(&fake, &clip), Outcome::Cancelled));
    assert_eq!(std::fs::read(&clip.path).unwrap(), b"video");
    assert_eq!(fake.replaced.get(), 0);
    assert!(leftovers(&clip).is_empty());
}

#[test]
fn a_clip_that_left_the_library_is_gone() {
    let dir = tempfile::tempdir().unwrap();
    let (fake, clip) = fake(dir.path(), &["Game"]);
    fake.library.delete_clip_with(clip.id, |p| Ok(std::fs::remove_file(p)?)).unwrap();
    assert!(matches!(go(&fake, &clip), Outcome::Gone));
}
