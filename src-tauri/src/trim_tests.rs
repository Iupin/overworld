//! Tests of the quick trim. The first part runs without FFmpeg (fake operations); the last
//! part runs the bundled FFmpeg on synthetic clips laid out like recorded ones and is
//! ignored by default: `cargo test --lib trim::tests -- --ignored`.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use super::*;
use crate::editor::probe::{Fps, Probed};
use crate::library::NewClip;
use crate::types::ClipTrack;

// ---- arguments ----

fn strings(items: &[&str]) -> Vec<String> {
    items.iter().map(|s| s.to_string()).collect()
}

#[test]
fn the_keyframe_probe_reads_one_video_packet_at_the_start_into_stderr() {
    assert_eq!(
        keyframe_probe_args(Path::new(r"C:\Clips\Game A\clip 1.mp4"), 3400),
        strings(&[
            "-hide_banner", "-v", "error", "-copyts", "-start_at_zero", "-ss", "3.400000", "-i", r"C:\Clips\Game A\clip 1.mp4",
            "-map", "0:v:0", "-c", "copy", "-frames:v", "1", "-f", "framecrc", "pipe:2",
        ])
    );
}

#[test]
fn the_cut_copies_every_stream_with_metadata_from_the_key_frame_to_the_end() {
    let (clip, out) = (Path::new(r"C:\Clips\G\a.mp4"), Path::new(r"C:\Clips\G\.overworld-trim-1-0.tmp.mp4"));
    assert_eq!(
        trim_args(clip, out, 3_000_066, 7600),
        strings(&[
            "-hide_banner", "-v", "error", "-y", "-ss", "3.000066", "-to", "7.600000", "-i", r"C:\Clips\G\a.mp4",
            "-map", "0", "-c", "copy", "-map_metadata", "0", "-movflags", "+faststart", "-f", "mp4",
            r"C:\Clips\G\.overworld-trim-1-0.tmp.mp4",
        ])
    );
    // From the start: no seek at all.
    assert_eq!(
        trim_args(clip, out, 0, 5500),
        strings(&[
            "-hide_banner", "-v", "error", "-y", "-to", "5.500000", "-i", r"C:\Clips\G\a.mp4",
            "-map", "0", "-c", "copy", "-map_metadata", "0", "-movflags", "+faststart", "-f", "mp4",
            r"C:\Clips\G\.overworld-trim-1-0.tmp.mp4",
        ])
    );
}

#[test]
fn positions_are_seconds_with_six_decimals() {
    assert_eq!(position_arg(0), "0.000000");
    assert_eq!(position_arg(3_000_066), "3.000066");
    assert_eq!(position_arg(61_500_000), "61.500000");
    assert_eq!(position_arg(7), "0.000007");
}

#[test]
fn the_keyframe_offset_is_read_from_framecrc() {
    let text = "#extradata 0:       31, 0xb54e0ae5\n#software: Lavf63.16.100\n#tb 0: 1/15360\n\
                #media_type 0: video\n#codec_id 0: h264\n#dimensions 0: 640x360\n#sar 0: 1/1\n\
                0,      -6144,      -6144,      512,      723, 0xa6b61312\n";
    assert_eq!(parse_keyframe_offset(text), Some((-6144, 1, 15360)));
    // B-frames: dts before pts; the pts counts.
    let text = "#tb 0: 1/15360\n0,       -512,          0,      256,      157, 0x816a22ad\n";
    assert_eq!(parse_keyframe_offset(text), Some((0, 1, 15360)));
    let text = "#tb 0: 1001/30000\n0,         -3,         -3,        1,      157, 0x816a22ad, F=0x5\n";
    assert_eq!(parse_keyframe_offset(text), Some((-3, 1001, 30000)));
    assert_eq!(parse_keyframe_offset("#tb 0: 1/15360\n"), None);
    assert_eq!(parse_keyframe_offset("0, 1, 2, 3, 4, 0x0\n"), None, "no time base");
    assert_eq!(parse_keyframe_offset("Invalid data found when processing input\n"), None);
}

#[test]
fn the_keyframe_time_is_rounded_up_to_whole_microseconds_and_never_negative() {
    assert_eq!(keyframe_us(46080, 1, 15360), 3_000_000);
    // 46081/15360 s = 3.000065104... s
    assert_eq!(keyframe_us(46081, 1, 15360), 3_000_066);
    assert_eq!(keyframe_us(0, 1, 15360), 0);
    assert_eq!(keyframe_us(30, 1001, 30000), 1_001_000);
    assert_eq!(keyframe_us(-512, 1, 15360), 0);
}

// ---- the trim, with fake operations ----

#[derive(Clone, Copy, PartialEq, Debug)]
enum Cut {
    Ok,
    /// FFmpeg writes part of the file, then fails.
    FailsMidway,
}

struct Fake {
    source: Probed,
    /// What probing the cut gives; `None`: probing fails.
    result: RefCell<Option<Probed>>,
    keyframe_us: i64,
    cut: Cut,
    replace_fails: bool,
    thumbnail: Option<PathBuf>,
    /// Runs once when the thumbnail is made (after the replace, before the library update).
    on_thumbnail: RefCell<Option<Box<dyn FnOnce()>>>,
    calls: RefCell<Vec<String>>,
}

const TRIMMED: &[u8] = b"trimmed clip bytes";
const ORIGINAL: &[u8] = b"original clip bytes, a little longer";

fn probed(duration_s: f64, titles: &[&str]) -> Probed {
    Probed {
        duration_s,
        video: Some((1920, 1080, Fps { num: 60, den: 1 })),
        audio_titles: titles.iter().map(|t| t.to_string()).collect(),
    }
}

impl Fake {
    fn new() -> Fake {
        let titles = ["Mix", "Game", "Microphone"];
        Fake {
            source: probed(30.0, &titles),
            result: RefCell::new(Some(probed(4.6, &titles))),
            keyframe_us: 3_000_000,
            cut: Cut::Ok,
            replace_fails: false,
            thumbnail: None,
            on_thumbnail: RefCell::new(None),
            calls: RefCell::new(Vec::new()),
        }
    }
}

impl TrimOps for Fake {
    fn probe(&self, file: &Path) -> Result<Probed> {
        let name = file.file_name().unwrap().to_string_lossy().into_owned();
        self.calls.borrow_mut().push(format!("probe {name}"));
        if name.starts_with(".overworld-trim-") {
            self.result.borrow().clone().ok_or_else(|| AppError::Ffmpeg("cannot read the file".into()))
        } else {
            Ok(self.source.clone())
        }
    }

    fn keyframe_us(&self, _clip: &Path, start_ms: i64) -> Result<i64> {
        self.calls.borrow_mut().push(format!("keyframe {start_ms}"));
        Ok(self.keyframe_us)
    }

    fn cut(&self, _clip: &Path, out: &Path, seek_us: i64, end_ms: i64) -> Result<()> {
        self.calls.borrow_mut().push(format!("cut {seek_us} {end_ms}"));
        match self.cut {
            Cut::Ok => {
                std::fs::write(out, TRIMMED)?;
                Ok(())
            }
            Cut::FailsMidway => {
                std::fs::write(out, &TRIMMED[..4])?;
                Err(AppError::Ffmpeg("trimming the clip failed: Conversion failed!".into()))
            }
        }
    }

    fn replace(&self, temp: &Path, clip: &Path) -> std::io::Result<()> {
        self.calls.borrow_mut().push("replace".into());
        if self.replace_fails {
            Err(std::io::Error::from(std::io::ErrorKind::PermissionDenied))
        } else {
            replace_file(temp, clip)
        }
    }

    fn thumbnail(&self, _clip: &Path, duration_ms: i64) -> Option<PathBuf> {
        self.calls.borrow_mut().push(format!("thumbnail {duration_ms}"));
        if let Some(hook) = self.on_thumbnail.borrow_mut().take() {
            hook();
        }
        let path = self.thumbnail.clone()?;
        std::fs::write(&path, b"jpg").ok()?;
        Some(path)
    }
}

/// A clip file in a game folder of a temp clips folder.
fn clip_file() -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("Ember Run");
    std::fs::create_dir_all(&folder).unwrap();
    let clip = folder.join("Ember Run 2026-12-14 10-00-00.mp4");
    std::fs::write(&clip, ORIGINAL).unwrap();
    (dir, clip)
}

/// The names in the clip's folder.
fn folder_names(clip: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(clip.parent().unwrap())
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

fn assert_untouched(clip: &Path) {
    assert_eq!(std::fs::read(clip).unwrap(), ORIGINAL, "the original clip changed");
    assert_eq!(
        folder_names(clip),
        vec![clip.file_name().unwrap().to_string_lossy().into_owned()],
        "a temporary file was left behind"
    );
}

#[test]
fn a_trim_replaces_the_clip_with_the_cut_from_the_key_frame() {
    let (_dir, clip) = clip_file();
    let fake = Fake::new();
    let trimmed = trim_file(&fake, &clip, 3400, 7600).unwrap();
    assert_eq!(trimmed, TrimmedFile { duration_ms: 4600, size_bytes: TRIMMED.len() as i64, start_ms: 3000 });
    assert_eq!(std::fs::read(&clip).unwrap(), TRIMMED);
    assert_eq!(folder_names(&clip), vec!["Ember Run 2026-12-14 10-00-00.mp4"]);
    let calls = fake.calls.borrow();
    assert_eq!(calls[0], "probe Ember Run 2026-12-14 10-00-00.mp4");
    assert_eq!(calls[1], "keyframe 3400");
    assert_eq!(calls[2], "cut 3000000 7600");
    assert!(calls[3].starts_with("probe .overworld-trim-"), "{calls:?}");
    assert_eq!(calls[4], "replace");
}

#[test]
fn a_trim_from_the_start_needs_no_key_frame() {
    let (_dir, clip) = clip_file();
    let fake = Fake::new();
    *fake.result.borrow_mut() = Some(probed(5.5, &["Mix", "Game", "Microphone"]));
    let trimmed = trim_file(&fake, &clip, 0, 5500).unwrap();
    assert_eq!(trimmed.start_ms, 0);
    assert!(!fake.calls.borrow().iter().any(|c| c.starts_with("keyframe")));
    assert!(fake.calls.borrow().contains(&"cut 0 5500".to_string()));
}

#[test]
fn an_end_past_the_clip_is_the_clips_end() {
    let (_dir, clip) = clip_file();
    let fake = Fake::new();
    *fake.result.borrow_mut() = Some(probed(27.0, &["Mix", "Game", "Microphone"]));
    trim_file(&fake, &clip, 3400, 30_400).unwrap();
    assert!(fake.calls.borrow().contains(&"cut 3000000 30000".to_string()), "{:?}", fake.calls.borrow());
}

#[test]
fn an_ffmpeg_failure_leaves_the_original_and_no_temporary_file() {
    let (_dir, clip) = clip_file();
    let fake = Fake { cut: Cut::FailsMidway, ..Fake::new() };
    let err = trim_file(&fake, &clip, 3400, 7600).unwrap_err();
    assert!(matches!(err, AppError::Ffmpeg(ref m) if m.contains("Conversion failed")), "{err:?}");
    assert_untouched(&clip);
    assert!(!fake.calls.borrow().contains(&"replace".to_string()));
}

#[test]
fn a_result_that_does_not_check_out_is_thrown_away() {
    let titles = ["Mix", "Game", "Microphone"];
    let no_video = Probed { video: None, ..probed(4.6, &titles) };
    let cases: Vec<(&str, Option<Probed>)> = vec![
        ("unreadable", None),
        ("no video", Some(no_video)),
        ("empty", Some(probed(0.0, &titles))),
        ("too long", Some(probed(4.2 + 2.1, &titles))),
        ("too short", Some(probed(4.2 - 2.1, &titles))),
        ("a track lost", Some(probed(4.6, &["Mix", "Game"]))),
        ("a title lost", Some(probed(4.6, &["Mix", "Game", ""]))),
    ];
    for (name, result) in cases {
        let (_dir, clip) = clip_file();
        let fake = Fake { result: RefCell::new(result), ..Fake::new() };
        let err = trim_file(&fake, &clip, 3400, 7600).unwrap_err();
        assert!(err.message().contains("did not check out"), "{name}: {err}");
        assert_untouched(&clip);
        assert!(!fake.calls.borrow().contains(&"replace".to_string()), "{name}");
    }
}

#[test]
fn the_length_is_checked_against_the_span_from_the_key_frame_the_cut_starts_at() {
    let titles = ["Mix", "Game", "Microphone"];
    // Asked 3.0..7.6 s; the key frame is 2 s earlier (as early as allowed), so the cut runs
    // 1.0..7.6 s and lasts 6.6 s (here a frame more): it checks out.
    let (_dir, clip) = clip_file();
    let fake = Fake { keyframe_us: 1_000_000, result: RefCell::new(Some(probed(6.63, &titles))), ..Fake::new() };
    let trimmed = trim_file(&fake, &clip, 3000, 7600).unwrap();
    assert_eq!((trimmed.start_ms, trimmed.duration_ms), (1000, 6630));

    // A result as long as the asked span would be missing the 2 s from the key frame: wrong.
    let (_dir, clip) = clip_file();
    let fake = Fake { keyframe_us: 1_000_000, result: RefCell::new(Some(probed(4.6, &titles))), ..Fake::new() };
    let err = trim_file(&fake, &clip, 3000, 7600).unwrap_err();
    assert!(err.message().contains("lasts 4.6 s instead of about 6.6 s"), "{err}");
    assert_untouched(&clip);
}

#[test]
fn a_failed_replace_leaves_the_original_and_no_temporary_file() {
    let (_dir, clip) = clip_file();
    let fake = Fake { replace_fails: true, ..Fake::new() };
    let err = trim_file(&fake, &clip, 3400, 7600).unwrap_err();
    assert!(err.message().contains("could not replace the clip"), "{err}");
    assert_untouched(&clip);
}

#[test]
fn spans_that_cannot_be_trimmed_are_refused_before_anything_runs() {
    let cases = [
        (-1, 5000, "start"),
        (3000, 3000, "at least 1 s"),
        (3000, 3999, "at least 1 s"),
        (5000, 4000, "at least 1 s"),
        (29_500, 31_000, "at least 1 s"),
        (0, 30_000, NOTHING_TO_TRIM_MESSAGE),
        (0, 30_500, NOTHING_TO_TRIM_MESSAGE),
    ];
    for (start, end, wanted) in cases {
        let (_dir, clip) = clip_file();
        let fake = Fake::new();
        let err = trim_file(&fake, &clip, start, end).unwrap_err();
        assert!(matches!(err, AppError::InvalidInput(_)), "{start}..{end}: {err:?}");
        assert!(err.message().contains(wanted), "{start}..{end}: {err}");
        assert!(!fake.calls.borrow().iter().any(|c| c.starts_with("cut")), "{start}..{end}");
        assert_untouched(&clip);
    }
}

#[test]
fn a_file_without_video_or_with_far_apart_key_frames_is_left_to_the_editor() {
    let (_dir, clip) = clip_file();
    let fake = Fake { source: Probed { video: None, ..probed(30.0, &["Mix"]) }, ..Fake::new() };
    let err = trim_file(&fake, &clip, 3400, 7600).unwrap_err();
    assert!(err.message().contains("no video"), "{err}");
    assert_untouched(&clip);

    // Key frames 10 s apart: the cut would start more than 2 s early.
    let fake = Fake { keyframe_us: 0, ..Fake::new() };
    let err = trim_file(&fake, &clip, 9000, 15_000).unwrap_err();
    assert!(err.message().contains("Editor"), "{err}");
    assert!(!fake.calls.borrow().iter().any(|c| c.starts_with("cut")));
    assert_untouched(&clip);

    // A key frame after the start (the probe misread): nothing is cut.
    let fake = Fake { keyframe_us: 3_500_000, ..Fake::new() };
    let err = trim_file(&fake, &clip, 3400, 7600).unwrap_err();
    assert!(err.message().contains("key frame"), "{err}");
    assert!(!fake.calls.borrow().iter().any(|c| c.starts_with("cut")));
    assert_untouched(&clip);
}

// ---- replacing the file ----

#[test]
fn the_replace_keeps_the_creation_time_and_takes_the_new_contents() {
    use std::os::windows::fs::FileTimesExt;
    let (_dir, clip) = clip_file();
    let created = std::time::SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
    let modified_before = std::time::SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_100);
    let file = std::fs::OpenOptions::new().write(true).open(&clip).unwrap();
    file.set_times(std::fs::FileTimes::new().set_created(created).set_modified(modified_before)).unwrap();
    drop(file);
    let temp = clip.with_file_name(".overworld-trim-1-0.tmp.mp4");
    std::fs::write(&temp, TRIMMED).unwrap();

    replace_file(&temp, &clip).unwrap();
    assert_eq!(std::fs::read(&clip).unwrap(), TRIMMED);
    assert!(!temp.exists());
    let meta = std::fs::metadata(&clip).unwrap();
    assert_eq!(meta.created().unwrap(), created);
    assert!(meta.modified().unwrap() > modified_before, "the modified time changes");
}

#[test]
fn a_replace_refused_by_windows_is_retried_then_reported_with_the_original_intact() {
    use std::os::windows::fs::OpenOptionsExt;
    let (_dir, clip) = clip_file();
    let temp = clip.with_file_name(".overworld-trim-1-0.tmp.mp4");
    std::fs::write(&temp, TRIMMED).unwrap();
    // Another program has the clip open without letting it be deleted or renamed over.
    let holder = std::fs::OpenOptions::new().read(true).share_mode(1 /* FILE_SHARE_READ */).open(&clip).unwrap();
    let started = Instant::now();
    assert!(replace_file(&temp, &clip).is_err());
    assert!(started.elapsed() >= REPLACE_RETRY, "gave up after {:?}", started.elapsed());
    drop(holder);
    assert_eq!(std::fs::read(&clip).unwrap(), ORIGINAL);
    assert_eq!(std::fs::read(&temp).unwrap(), TRIMMED, "the caller removes the temporary file");
}

#[test]
fn a_replace_succeeds_once_the_other_program_lets_go() {
    use std::os::windows::fs::OpenOptionsExt;
    let (_dir, clip) = clip_file();
    let temp = clip.with_file_name(".overworld-trim-1-0.tmp.mp4");
    std::fs::write(&temp, TRIMMED).unwrap();
    let holder = std::fs::OpenOptions::new().read(true).share_mode(1).open(&clip).unwrap();
    let release = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(300));
        drop(holder);
    });
    replace_file(&temp, &clip).unwrap();
    release.join().unwrap();
    assert_eq!(std::fs::read(&clip).unwrap(), TRIMMED);
}

/// Replace steps that record what they are asked to do.
#[derive(Default)]
struct Steps {
    log: RefCell<Vec<String>>,
    flush_fails: bool,
}

impl ReplaceSteps for Steps {
    fn flush(&self, temp: &Path, created: Option<std::time::SystemTime>) -> std::io::Result<()> {
        let name = temp.file_name().unwrap().to_string_lossy().into_owned();
        self.log.borrow_mut().push(format!("flush {name} created {}", created.is_some()));
        if self.flush_fails {
            Err(std::io::Error::other("the disk is full"))
        } else {
            Ok(())
        }
    }
    fn rename(&self, _temp: &Path, _clip: &Path) -> std::io::Result<()> {
        self.log.borrow_mut().push("rename".into());
        Ok(())
    }
}

#[test]
fn the_trimmed_file_is_on_disk_before_it_replaces_the_clip() {
    let (_dir, clip) = clip_file();
    let temp = clip.with_file_name(".overworld-trim-1-0.tmp.mp4");
    let steps = Steps::default();
    replace_with(&steps, &temp, &clip).unwrap();
    assert_eq!(*steps.log.borrow(), ["flush .overworld-trim-1-0.tmp.mp4 created true", "rename"]);

    // Also when the clip's creation time cannot be read.
    let steps = Steps::default();
    replace_with(&steps, &temp, &clip.with_file_name("gone.mp4")).unwrap();
    assert_eq!(*steps.log.borrow(), ["flush .overworld-trim-1-0.tmp.mp4 created false", "rename"]);
}

#[test]
fn a_trimmed_file_that_cannot_be_written_to_disk_never_replaces_the_clip() {
    let (_dir, clip) = clip_file();
    let temp = clip.with_file_name(".overworld-trim-1-0.tmp.mp4");
    let steps = Steps { flush_fails: true, ..Steps::default() };
    let err = replace_with(&steps, &temp, &clip).unwrap_err();
    assert!(err.to_string().contains("the disk is full"), "{err}");
    assert!(!steps.log.borrow().contains(&"rename".to_string()));
}

#[test]
fn the_real_flush_keeps_the_creation_time_and_fails_for_a_missing_file() {
    let (_dir, clip) = clip_file();
    let temp = clip.with_file_name(".overworld-trim-1-0.tmp.mp4");
    std::fs::write(&temp, TRIMMED).unwrap();
    let created = std::time::SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
    DiskSteps.flush(&temp, Some(created)).unwrap();
    assert_eq!(std::fs::metadata(&temp).unwrap().created().unwrap(), created);
    assert!(DiskSteps.flush(&clip.with_file_name("missing.tmp.mp4"), None).is_err());
}

#[test]
fn the_temporary_file_is_one_the_startup_sweep_and_the_rescan_know() {
    let name = recorder_temp_name(TEMP_KIND, 42, 7);
    assert!(crate::library::names::is_recorder_temp(Path::new(&name)), "{name}");
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().join("Ember Run");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join(&name), b"left by a crash").unwrap();
    assert_eq!(crate::library::names::remove_stale_recorder_temps(dir.path(), 1), 1);
}

// ---- the library ----

fn library_with_clip(clip: &Path, thumbnail: Option<PathBuf>) -> (Library, i64) {
    let library = Library::open_in_memory().unwrap();
    let older = library
        .add_clip(NewClip {
            path: clip.with_file_name("older.mp4"),
            game_id: "steam:1".into(),
            game_name: "Ember Run".into(),
            name: "older".into(),
            created_at: 1_000,
            duration_ms: 10_000,
            size_bytes: 10,
            thumbnail_path: None,
            tracks: vec![],
        })
        .unwrap();
    let added = library
        .add_clip(NewClip {
            path: clip.to_path_buf(),
            game_id: "steam:1".into(),
            game_name: "Ember Run".into(),
            name: "Boss fight".into(),
            created_at: 2_000,
            duration_ms: 30_000,
            size_bytes: ORIGINAL.len() as i64,
            thumbnail_path: thumbnail,
            tracks: vec![
                ClipTrack { index: 1, label: "Game".into(), in_mix: true },
                ClipTrack { index: 2, label: "Microphone".into(), in_mix: false },
            ],
        })
        .unwrap();
    library.set_tags(added.id, &["clutch".into(), "boss".into()]).unwrap();
    let _ = older;
    (library, added.id)
}

#[test]
fn a_trimmed_clip_keeps_its_identity_and_gets_new_length_size_and_thumbnail() {
    let (dir, clip) = clip_file();
    let old_thumb = dir.path().join("old.jpg");
    std::fs::write(&old_thumb, b"old jpg").unwrap();
    let (library, id) = library_with_clip(&clip, Some(old_thumb.clone()));
    let before = library.get(id).unwrap();
    let order_before: Vec<i64> = library.list_clips().unwrap().iter().map(|c| c.id).collect();
    let new_thumb = dir.path().join("new.jpg");
    let fake = Fake { thumbnail: Some(new_thumb.clone()), ..Fake::new() };
    let discarded = RefCell::new(Vec::new());

    let after = trim_clip(&fake, &library, id, 3400, 7600, |id| discarded.borrow_mut().push(id)).unwrap();

    assert_eq!(after.duration_ms, 4600);
    assert_eq!(after.size_bytes, TRIMMED.len() as i64);
    assert_eq!(after.thumbnail_path, Some(new_thumb.clone()));
    assert!(fake.calls.borrow().contains(&"thumbnail 4600".to_string()));
    assert!(!old_thumb.exists(), "the old thumbnail goes");
    assert_eq!(
        (after.id, &after.path, &after.name, &after.game_id, &after.game_name, after.created_at, &after.tags, &after.tracks),
        (before.id, &before.path, &before.name, &before.game_id, &before.game_name, before.created_at, &before.tags, &before.tracks)
    );
    assert_eq!(library.get(id).unwrap(), after);
    let order_after: Vec<i64> = library.list_clips().unwrap().iter().map(|c| c.id).collect();
    assert_eq!(order_after, order_before, "its place in the library stays");
    assert_eq!(*discarded.borrow(), vec![id], "the Editor draft goes");
}

#[test]
fn a_trimmed_clip_keeps_its_old_thumbnail_when_no_new_one_can_be_made() {
    let (dir, clip) = clip_file();
    let old_thumb = dir.path().join("old.jpg");
    std::fs::write(&old_thumb, b"old jpg").unwrap();
    let (library, id) = library_with_clip(&clip, Some(old_thumb.clone()));
    let after = trim_clip(&Fake::new(), &library, id, 3400, 7600, |_| {}).unwrap();
    assert_eq!(after.thumbnail_path, Some(old_thumb.clone()));
    assert!(old_thumb.exists());
}

#[test]
fn a_failed_trim_changes_neither_the_library_nor_the_draft() {
    for fake in [Fake { cut: Cut::FailsMidway, ..Fake::new() }, Fake { replace_fails: true, ..Fake::new() }] {
        let (_dir, clip) = clip_file();
        let (library, id) = library_with_clip(&clip, None);
        let before = library.get(id).unwrap();
        let discarded = RefCell::new(Vec::new());
        assert!(trim_clip(&fake, &library, id, 3400, 7600, |id| discarded.borrow_mut().push(id)).is_err());
        assert_eq!(library.get(id).unwrap(), before);
        assert!(discarded.borrow().is_empty());
        assert_untouched(&clip);
    }
}

#[test]
fn a_trim_whose_library_update_fails_says_that_the_clip_was_trimmed() {
    let (_dir, clip) = clip_file();
    let (library, id) = library_with_clip(&clip, None);
    let library = std::rc::Rc::new(library);
    let gone = library.clone();
    let replaced = std::rc::Rc::new(RefCell::new(Vec::new()));
    let seen = replaced.clone();
    let path = clip.clone();
    // The row disappears between the replace and its update (deleting it takes the file).
    let fake = Fake {
        on_thumbnail: RefCell::new(Some(Box::new(move || {
            *seen.borrow_mut() = std::fs::read(&path).unwrap();
            gone.delete_clip(id).unwrap();
        }))),
        ..Fake::new()
    };
    let discarded = RefCell::new(Vec::new());
    let err = trim_clip(&fake, &library, id, 3400, 7600, |id| discarded.borrow_mut().push(id)).unwrap_err();
    let message = err.message();
    assert!(message.starts_with("[trim-library] The clip was trimmed, but"), "{message}");
    assert_eq!(*replaced.borrow(), TRIMMED, "the file was the trimmed one");
    assert_eq!(*discarded.borrow(), vec![id], "the draft no longer fits it");
}

#[test]
fn the_editor_says_whether_a_clip_has_a_draft_until_it_is_discarded() {
    use crate::editor::model::tests::{project, seg};
    let dir = tempfile::tempdir().unwrap();
    let editor = crate::editor::Editor::new(dir.path());
    assert!(!editor.has_draft(7));
    editor.save_draft(&project(vec![seg(0.0, 2.0, 1.0)])).unwrap();
    assert!(editor.has_draft(7));
    assert!(!editor.has_draft(8));
    editor.discard_draft(7);
    assert!(!editor.has_draft(7));
}

#[test]
fn an_unknown_clip_is_refused() {
    let library = Library::open_in_memory().unwrap();
    assert!(matches!(trim_clip(&Fake::new(), &library, 99, 0, 5000, |_| {}), Err(AppError::InvalidInput(_))));
}

// ---- the library gate ----

#[test]
fn the_gate_is_taken_at_once_when_free_and_held_for_the_trim() {
    let gate = Mutex::new(());
    let guard = library_gate(&gate, GATE_WAIT).unwrap();
    // What the update install's busy check sees meanwhile.
    assert!(matches!(gate.try_lock(), Err(std::sync::TryLockError::WouldBlock)));
    drop(guard);
    assert!(gate.try_lock().is_ok());
}

#[test]
fn the_gate_waits_for_a_short_rescan_and_refuses_a_long_one() {
    let gate = Arc::new(Mutex::new(()));
    let (held_tx, held_rx) = std::sync::mpsc::channel();
    let holder = {
        let gate = gate.clone();
        std::thread::spawn(move || {
            let _held = gate.lock().unwrap();
            held_tx.send(()).unwrap();
            std::thread::sleep(Duration::from_millis(300));
        })
    };
    held_rx.recv().unwrap();
    assert!(library_gate(&gate, Duration::from_secs(5)).is_ok(), "a short rescan is waited for");
    holder.join().unwrap();

    let _long = gate.lock().unwrap();
    let started = Instant::now();
    let err = library_gate(&gate, Duration::from_millis(200)).unwrap_err();
    assert!(started.elapsed() >= Duration::from_millis(200));
    assert_eq!(err.message(), BUSY_MESSAGE);
}

// ---- with the bundled FFmpeg ----

mod ffmpeg {
    use super::*;
    use crate::editor::samples::{beep, ffmpeg, source, spec, tone, Source};
    use std::process::Command;

    fn ops<'a>(ffmpeg: &'a Path, thumbs: &'a Path) -> FfmpegOps<'a> {
        FfmpegOps { ffmpeg, thumbs_dir: thumbs }
    }

    fn run(args: &[&str]) -> Vec<u8> {
        let out = Command::new(ffmpeg()).args(args).output().unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        out.stdout
    }

    /// Audio stream `a` (0 = Mix) as mono 48 kHz samples.
    fn samples(file: &Path, a: usize) -> Vec<f32> {
        let f = file.to_string_lossy();
        let map = format!("0:a:{a}");
        let raw = run(&["-v", "error", "-i", &f, "-map", &map, "-ac", "1", "-ar", "48000", "-f", "f32le", "-"]);
        raw.as_chunks::<4>().0.iter().map(|b| f32::from_le_bytes(*b)).collect()
    }

    /// Mean brightness of every decoded frame, in decode-and-show order, as a player shows
    /// them (edit lists applied).
    fn frame_means(file: &Path) -> Vec<f64> {
        let f = file.to_string_lossy();
        let raw = run(&["-v", "error", "-i", &f, "-map", "0:v:0", "-vf", "scale=64:36", "-fps_mode", "passthrough", "-pix_fmt", "gray", "-f", "rawvideo", "-"]);
        raw.as_chunks::<{ 64 * 36 }>()
            .0
            .iter()
            .map(|fr| fr.iter().map(|&b| f64::from(b)).sum::<f64>() / (64.0 * 36.0))
            .collect()
    }

    fn flashes(file: &Path) -> Vec<usize> {
        let means = frame_means(file);
        (0..means.len()).filter(|&i| means[i] > 200.0 && (i == 0 || means[i - 1] <= 200.0)).collect()
    }

    /// Onset times (s) of beeps: where the level rises above 0.05 after 20 ms of quiet.
    fn onsets(x: &[f32]) -> Vec<f64> {
        let mut out = Vec::new();
        let mut quiet = 48_000;
        for (i, &v) in x.iter().enumerate() {
            if v.abs() > 0.05 {
                if quiet >= 960 {
                    out.push(i as f64 / 48_000.0);
                }
                quiet = 0;
            } else {
                quiet += 1;
            }
        }
        out
    }

    /// Each track's edit list as `(segment duration, media time)` entries, in track order,
    /// read from the MP4's boxes.
    fn edit_lists(file: &Path) -> Vec<Vec<(u64, i64)>> {
        fn boxes(b: &[u8], mut off: usize, end: usize, out: &mut Vec<Vec<(u64, i64)>>) {
            while off + 8 <= end {
                let mut size = u32::from_be_bytes(b[off..off + 4].try_into().unwrap()) as usize;
                let kind = &b[off + 4..off + 8];
                let mut header = 8;
                if size == 1 {
                    size = u64::from_be_bytes(b[off + 8..off + 16].try_into().unwrap()) as usize;
                    header = 16;
                } else if size == 0 {
                    size = end - off;
                }
                match kind {
                    b"trak" => {
                        out.push(Vec::new());
                        boxes(b, off + header, off + size, out);
                    }
                    b"moov" | b"edts" => boxes(b, off + header, off + size, out),
                    b"elst" => {
                        let d = off + header;
                        let version = b[d];
                        let count = u32::from_be_bytes(b[d + 4..d + 8].try_into().unwrap()) as usize;
                        let mut at = d + 8;
                        for _ in 0..count {
                            let entry = if version == 1 {
                                let e = (
                                    u64::from_be_bytes(b[at..at + 8].try_into().unwrap()),
                                    i64::from_be_bytes(b[at + 8..at + 16].try_into().unwrap()),
                                );
                                at += 20;
                                e
                            } else {
                                let e = (
                                    u64::from(u32::from_be_bytes(b[at..at + 4].try_into().unwrap())),
                                    i64::from(i32::from_be_bytes(b[at + 4..at + 8].try_into().unwrap())),
                                );
                                at += 12;
                                e
                            };
                            out.last_mut().unwrap().push(entry);
                        }
                    }
                    _ => {}
                }
                off += size;
            }
        }
        let bytes = std::fs::read(file).unwrap();
        let mut out = Vec::new();
        boxes(&bytes, 0, bytes.len(), &mut out);
        out
    }

    /// The top-level boxes' kinds.
    fn top_boxes(file: &Path) -> Vec<String> {
        let b = std::fs::read(file).unwrap();
        let (mut off, mut kinds) = (0usize, Vec::new());
        while off + 8 <= b.len() {
            let mut size = u32::from_be_bytes(b[off..off + 4].try_into().unwrap()) as usize;
            if size == 1 {
                size = u64::from_be_bytes(b[off + 8..off + 16].try_into().unwrap()) as usize;
            }
            kinds.push(String::from_utf8_lossy(&b[off + 4..off + 8]).into_owned());
            off += if size == 0 { b.len() } else { size };
        }
        kinds
    }

    /// The first video packet's (dts, pts) in seconds, as stored.
    fn first_video_packet(file: &Path) -> (f64, f64) {
        let f = file.to_string_lossy();
        let text = String::from_utf8(run(&["-v", "error", "-i", &f, "-map", "0:v:0", "-c", "copy", "-frames:v", "1", "-f", "framecrc", "-"])).unwrap();
        let (_, num, den) = parse_keyframe_offset(&text).unwrap();
        let line = text.lines().find(|l| l.starts_with("0,")).unwrap();
        let fields: Vec<f64> = line.split(',').skip(1).take(2).map(|f| f.trim().parse().unwrap()).collect();
        (fields[0] * num as f64 / den as f64, fields[1] * num as f64 / den as f64)
    }

    fn beeping() -> Vec<crate::editor::samples::SampleTrack> {
        vec![beep("Microphone", 1000.0, 0.5), tone("Game", 300.0, 0.1)]
    }

    /// A 12 s 60 fps sample (key frame and white flash at every whole second, a beep on the
    /// Microphone track at every whole second).
    fn sample() -> Source {
        source(&spec(640, 360, 60, 12.0, beeping(), 1))
    }

    fn duration_s(file: &Path) -> f64 {
        crate::editor::probe::probe(&ffmpeg(), file).unwrap().duration_s
    }

    /// Flashes (at frame rate `fps`) and beeps of the Microphone track line up within 10 ms.
    /// The audio may run up to one packet past the last frame (and catch the start of a beep
    /// whose flash is cut off): beeps after the video are not counted.
    fn assert_in_sync(file: &Path, fps: f64) {
        let flash_times: Vec<f64> = flashes(file).iter().map(|&f| f as f64 / fps).collect();
        let video_end = frame_means(file).len() as f64 / fps;
        let beeps: Vec<f64> = onsets(&samples(file, 1)).into_iter().filter(|&b| b < video_end).collect();
        assert!(!flash_times.is_empty());
        assert_eq!(flash_times.len(), beeps.len(), "flashes {flash_times:?}, beeps {beeps:?}");
        for (flash, beep) in flash_times.iter().zip(&beeps) {
            assert!((flash - beep).abs() < 0.010, "flash at {flash}, beep at {beep}");
        }
    }

    #[test]
    #[ignore = "runs the bundled ffmpeg (slow)"]
    fn a_trim_starts_at_the_key_frame_keeps_every_track_and_stays_in_sync() {
        let src = sample();
        let thumbs = src.dir.path().join("thumbs");
        let ffmpeg = ffmpeg();
        let probed_before = crate::editor::probe::probe(&ffmpeg, &src.clip.path).unwrap();
        let trimmed = trim_file(&ops(&ffmpeg, &thumbs), &src.clip.path, 3400, 7600).unwrap();
        let file = &src.clip.path;

        // The start moved back to the key frame at 3 s; the end is where asked.
        assert_eq!(trimmed.start_ms, 3000);
        let real = duration_s(file);
        println!("asked 3.400..7.600 (4.200 s): starts at 3.000, lasts {real:.3} s");
        assert!((real - 4.6).abs() < 0.03, "{real}");
        assert_eq!(trimmed.duration_ms, (real * 1000.0).round() as i64);
        assert_eq!(trimmed.size_bytes, std::fs::metadata(file).unwrap().len() as i64);

        // Every audio track with its title, the video's size and rate.
        let probed = crate::editor::probe::probe(&ffmpeg, file).unwrap();
        assert_eq!(probed.audio_titles, probed_before.audio_titles);
        assert_eq!(probed.audio_titles, vec!["Mix", "Microphone", "Game"]);
        assert_eq!(probed.video, probed_before.video);

        // The video starts at 0 on its key frame (the flash at source 3 s): no edit list
        // hides frames before the start, so a player shows the first frame at once.
        assert_eq!(first_video_packet(file), (0.0, 0.0));
        let lists = edit_lists(file);
        assert_eq!(lists.len(), 4);
        assert_eq!(lists[0].len(), 1, "one edit, no empty edit before the video: {lists:?}");
        assert_eq!(lists[0][0].1, 0, "the video's edit starts at its first frame: {lists:?}");
        for audio in &lists[1..] {
            assert_eq!(audio.len(), 1, "{lists:?}");
            // At most one AAC frame of the first audio packet comes before the key frame.
            assert!((0..=1024 + 1024).contains(&audio[0].1), "{lists:?}");
        }
        assert_eq!(flashes(file)[..5], [0, 60, 120, 180, 240]);
        assert_in_sync(file, 60.0);
        // The index is at the front (+faststart).
        assert_eq!(top_boxes(file)[..2], ["ftyp".to_string(), "moov".to_string()]);
        // Nothing left beside the clip.
        assert_eq!(folder_names(file), vec![file.file_name().unwrap().to_string_lossy().into_owned()]);
    }

    #[test]
    #[ignore = "runs the bundled ffmpeg (slow)"]
    fn trims_at_many_starts_last_from_the_key_frame_to_the_end() {
        let src = sample();
        let ffmpeg = ffmpeg();
        let thumbs = src.dir.path().join("thumbs");
        let original = std::fs::read(&src.clip.path).unwrap();
        for (start, end, key) in [(0, 5500, 0), (500, 9000, 0), (1000, 9000, 1000), (2999, 9000, 2000), (5017, 12_000, 5000), (10_900, 11_950, 10_000)] {
            std::fs::write(&src.clip.path, &original).unwrap();
            let trimmed = trim_file(&ops(&ffmpeg, &thumbs), &src.clip.path, start, end).unwrap();
            let real = duration_s(&src.clip.path);
            let expected = (end - key) as f64 / 1000.0;
            println!("asked {start}..{end} ms ({} ms): starts at {} ms, lasts {real:.3} s", end - start, trimmed.start_ms);
            assert_eq!(trimmed.start_ms, key, "{start}..{end}");
            assert!((real - expected).abs() < 0.03, "{start}..{end}: {real} s, expected {expected}");
            assert_eq!(first_video_packet(&src.clip.path), (0.0, 0.0), "{start}..{end}");
            assert_eq!(flashes(&src.clip.path)[0], 0, "{start}..{end}: the first frame is the key frame");
            assert_in_sync(&src.clip.path, 60.0);
        }
    }

    #[test]
    #[ignore = "runs the bundled ffmpeg (slow)"]
    fn a_trim_of_a_library_clip_makes_a_new_thumbnail() {
        let src = sample();
        let ffmpeg = ffmpeg();
        let thumbs = src.dir.path().join("thumbs");
        let library = Library::open_in_memory().unwrap();
        let mut new = NewClip {
            path: src.clip.path.clone(),
            game_id: "steam:1".into(),
            game_name: "Ember Run".into(),
            name: src.clip.name.clone(),
            created_at: 5,
            duration_ms: 12_000,
            size_bytes: std::fs::metadata(&src.clip.path).unwrap().len() as i64,
            thumbnail_path: None,
            tracks: src.clip.tracks.clone(),
        };
        new.thumbnail_path = crate::recorder::save::thumbnail(&ffmpeg, &new.path, &thumbs, 12_000);
        let old_thumb = new.thumbnail_path.clone().unwrap();
        let id = library.add_clip(new).unwrap().id;
        let clip = trim_clip(&ops(&ffmpeg, &thumbs), &library, id, 2500, 6000, |_| {}).unwrap();
        let thumb = clip.thumbnail_path.clone().unwrap();
        assert_ne!(thumb, old_thumb, "a new name, so the webview loads it afresh");
        assert!(thumb.is_file());
        assert!(!old_thumb.exists());
        assert!((clip.duration_ms - 4000).abs() < 30, "{}", clip.duration_ms);
        assert_eq!(clip.created_at, 5);
    }

    #[test]
    #[ignore = "runs the bundled ffmpeg (slow)"]
    fn a_failing_ffmpeg_leaves_the_clip_and_no_temporary_file() {
        let src = sample();
        let ffmpeg = ffmpeg();
        let thumbs = src.dir.path().join("thumbs");
        let original = std::fs::read(&src.clip.path).unwrap();
        // The cut fails: its output folder is not writable as a file name (a folder with the
        // same name is in the way of the temporary file is not possible to arrange, so the
        // input is cut off instead: FFmpeg cannot read past the damage).
        let broken = src.clip.path.with_file_name("broken.mp4");
        std::fs::write(&broken, &original[..original.len() / 3]).unwrap();
        let err = trim_file(&ops(&ffmpeg, &thumbs), &broken, 3400, 7600);
        assert!(err.is_err(), "{err:?}");
        let names = folder_names(&broken);
        assert!(!names.iter().any(|n| n.starts_with(".overworld-trim-")), "{names:?}");
        assert_eq!(std::fs::read(&src.clip.path).unwrap(), original);
    }

    /// Key frames 8 s apart (OpenH264 with a fixed GOP, as some imported clips have): a start up
    /// to 2 s after a key frame cuts from that key frame, and the length is checked from there.
    #[test]
    #[ignore = "runs the bundled ffmpeg (slow)"]
    fn a_trim_from_a_key_frame_2_s_early_checks_out_with_far_apart_key_frames() {
        let dir = tempfile::tempdir().unwrap();
        let clip = dir.path().join("sparse.mp4");
        let made = Command::new(ffmpeg())
            .args(["-hide_banner", "-v", "error", "-y", "-f", "lavfi", "-i", "testsrc2=s=640x360:r=30:d=12"])
            .args(["-f", "lavfi", "-i", "sine=f=440:d=12:sample_rate=48000"])
            .args(["-map", "0:v", "-c:v", "libopenh264", "-b:v", "2M", "-g", "240"])
            .args(["-map", "1:a", "-c:a", "aac", "-metadata:s:a:0", "handler_name=Mix", "-movflags", "+faststart"])
            .arg(&clip)
            .output()
            .unwrap();
        assert!(made.status.success(), "{}", String::from_utf8_lossy(&made.stderr));
        let original = std::fs::read(&clip).unwrap();
        let ffmpeg = ffmpeg();
        let thumbs = dir.path().join("thumbs");
        // Key frames at 0 and 8 s: 2.0..10.0 starts at 0 (exactly 2 s early), 9.5..11.0 at 8.
        for (start, end, key) in [(2000, 10_000, 0), (1500, 6000, 0), (9500, 11_000, 8000)] {
            std::fs::write(&clip, &original).unwrap();
            let trimmed = trim_file(&ops(&ffmpeg, &thumbs), &clip, start, end).unwrap_or_else(|e| panic!("{start}..{end}: {e}"));
            let real = duration_s(&clip);
            let expected = (end - key) as f64 / 1000.0;
            println!("sparse key frames: asked {start}..{end} ms: starts at {} ms, lasts {real:.3} s", trimmed.start_ms);
            assert_eq!(trimmed.start_ms, key, "{start}..{end}");
            assert!((real - expected).abs() < 0.05, "{start}..{end}: {real} s, expected {expected}");
        }
        // More than 2 s after the key frame: left to the Editor, the clip untouched.
        std::fs::write(&clip, &original).unwrap();
        let err = trim_file(&ops(&ffmpeg, &thumbs), &clip, 3000, 10_000).unwrap_err();
        assert!(err.message().contains("Editor"), "{err}");
        assert_eq!(std::fs::read(&clip).unwrap(), original);
    }

    /// NVENC writes B-frames: the video's first pts is after its first dts and the stream
    /// has a composition offset. Skipped where there is no NVIDIA encoder.
    #[test]
    #[ignore = "runs the bundled ffmpeg with NVENC (slow)"]
    fn a_clip_with_b_frames_starts_at_its_key_frame_and_stays_in_sync() {
        let dir = tempfile::tempdir().unwrap();
        let clip = dir.path().join("nv.mp4");
        let w = "0.5*sin(2*PI*1000*t)*lt(mod(t,1),0.05)";
        let video = "testsrc2=s=640x360:r=60:d=12,drawbox=x=0:y=0:w=iw:h=ih:color=white:t=fill:enable='lt(mod(n,60),1)'";
        let audio = format!("aevalsrc='{w}|{w}':s=48000:c=stereo:d=12");
        let made = Command::new(ffmpeg())
            .args(["-hide_banner", "-v", "error", "-y", "-f", "lavfi", "-i", video, "-f", "lavfi", "-i", &audio])
            .args(["-map", "0:v", "-pix_fmt", "nv12", "-c:v", "h264_nvenc", "-preset", "p4", "-rc", "cbr", "-b:v", "4000k", "-g", "60", "-forced-idr", "1", "-bf", "2"])
            .args(["-map", "1:a", "-map", "1:a", "-c:a", "aac", "-metadata:s:a:0", "handler_name=Mix", "-metadata:s:a:1", "handler_name=Microphone", "-movflags", "+faststart"])
            .arg(&clip)
            .output()
            .unwrap();
        if !made.status.success() {
            println!("skipped: no NVENC here ({})", String::from_utf8_lossy(&made.stderr).trim());
            return;
        }
        let source_video_edit = edit_lists(&clip)[0].clone();
        let ffmpeg = ffmpeg();
        let thumbs = dir.path().join("thumbs");
        let trimmed = trim_file(&ops(&ffmpeg, &thumbs), &clip, 5300, 9100).unwrap();
        let real = duration_s(&clip);
        println!("B-frames: asked 5.300..9.100: starts at {} ms, lasts {real:.3} s", trimmed.start_ms);
        assert_eq!(trimmed.start_ms, 5000);
        assert!((real - 4.1).abs() < 0.05, "{real}");
        // The same composition shift as the source, nothing hidden beyond it.
        assert_eq!(edit_lists(&clip)[0], vec![(edit_lists(&clip)[0][0].0, source_video_edit[0].1)]);
        let (_, pts) = first_video_packet(&clip);
        assert_eq!(pts, 0.0);
        assert_eq!(flashes(&clip)[..3], [0, 60, 120]);
        assert_in_sync(&clip, 60.0);
        assert_eq!(crate::editor::probe::probe(&ffmpeg, &clip).unwrap().audio_titles, vec!["Mix", "Microphone"]);
    }
}
