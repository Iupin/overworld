//! The job with fake FFmpeg runs and a fake replace (the real ones: `ffmpeg_tests`).

use std::cell::{Cell, RefCell};
use std::os::windows::process::ExitStatusExt;
use std::path::Path;
use std::process::ExitStatus;
use std::sync::atomic::AtomicBool;
use std::sync::{Mutex, MutexGuard};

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
    /// The OS error the replace fails with, if any.
    replace_error: Option<i32>,
    /// Rewrites the clip while the mix is being written (another change got in first).
    touch_clip_while_writing: bool,
    cancel_while_writing: bool,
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
        replace_error: None,
        touch_clip_while_writing: false,
        cancel_while_writing: false,
        runs: RefCell::new(Vec::new()),
        replaced: Cell::new(0),
    };
    (fake, clip)
}

struct FakeTools<'a>(&'a Fake);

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
        let measures_before = !self.0.runs.borrow().iter().any(|r| r.contains("ebur128"));
        self.0.runs.borrow_mut().push(joined.clone());
        let stderr = if joined.contains("ebur128") {
            summary(if measures_before { self.0.before } else { self.0.after })
        } else {
            // Writing: the last argument is the temporary file.
            let out = args.last().unwrap();
            std::fs::write(out, b"normalised").unwrap();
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
    fn replace(&self, temp: &Path, clip: &Path) -> std::io::Result<()> {
        self.0.replaced.set(self.0.replaced.get() + 1);
        match self.0.replace_error {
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
    fn tools(&self) -> Result<Box<dyn JobTools + '_>> {
        if self.no_ffmpeg {
            return Err(AppError::FfmpegMissing("FFmpeg is needed".into()));
        }
        Ok(Box::new(FakeTools(self)))
    }
    fn gate(&self) -> Option<MutexGuard<'_, ()>> {
        (!self.gate_taken).then(|| self.gate.lock().unwrap())
    }
}

fn request(clip: &Clip) -> Request {
    Request { clip_id: clip.id, asked: false, released: false }
}

fn go(fake: &Fake, clip: &Clip) -> Outcome {
    run(fake, &request(clip), &AtomicBool::new(false))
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
    assert_eq!(std::fs::read(&clip.path).unwrap(), b"normalised");
    assert_eq!(done.loudness, Some(ClipLoudness { before_lufs: Some(-31.0), after_lufs: Some(-23.0) }));
    assert_eq!(done.size_bytes, 10, "the new file's size");
    assert_eq!((done.created_at, done.duration_ms, done.name.clone()), (7, clip.duration_ms, clip.name.clone()));
    assert_eq!(fake.library.get(clip.id).unwrap(), done);
    assert!(leftovers(&clip).is_empty(), "{:?}", leftovers(&clip));
    let runs = fake.runs.borrow();
    assert_eq!(runs.len(), 3);
    assert!(runs[1].contains("[0:a:1][0:a:2]amix") && runs[1].contains("volume=8.00dB[mix]"), "{}", runs[1]);
    assert!(runs[1].contains(".overworld-loudness-"), "the temp file's kind: {}", runs[1]);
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
fn a_clip_held_by_another_program_is_deferred_and_left_as_it_was() {
    let dir = tempfile::tempdir().unwrap();
    let (mut fake, clip) = fake(dir.path(), &["Game"]);
    fake.replace_error = Some(32); // ERROR_SHARING_VIOLATION
    assert!(matches!(go(&fake, &clip), Outcome::Deferred(why) if why.contains("open in another program")));
    assert_eq!(std::fs::read(&clip.path).unwrap(), b"video");
    assert_eq!(fake.library.get(clip.id).unwrap().loudness, None);
    assert!(leftovers(&clip).is_empty(), "{:?}", leftovers(&clip));
}

#[test]
fn a_replace_that_fails_for_good_fails_and_keeps_the_original() {
    let dir = tempfile::tempdir().unwrap();
    let (mut fake, clip) = fake(dir.path(), &["Game"]);
    fake.replace_error = Some(112); // ERROR_DISK_FULL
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
    assert!(matches!(go(&fake, &clip), Outcome::Deferred(why) if why.contains("changed")));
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
    assert!(matches!(outcome, Outcome::Deferred(why) if why.contains("changed")));
    assert!(matches!(run(&fake, &stale, &AtomicBool::new(false)), Outcome::Done(_)));
}

#[test]
fn a_busy_clip_is_deferred_before_anything_runs() {
    let dir = tempfile::tempdir().unwrap();
    let (mut fake, clip) = fake(dir.path(), &["Game"]);
    fake.busy = Some("open in the player".into());
    assert!(matches!(go(&fake, &clip), Outcome::Deferred(why) if why == "open in the player"));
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
    assert!(matches!(go(&fake, &clip), Outcome::Deferred(why) if why.contains("busy")));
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
