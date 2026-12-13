//! Recorder tests. The `#[ignore]` ones run the bundled ffmpeg with the real-time `testsrc`
//! video source and, for audio, a tone writer feeding a real named pipe (no WASAPI, no
//! desktop or game capture). Every ffmpeg they start is checked to be gone afterwards.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use super::audio_source::{AudioBackend, AudioHandle};
use super::child::{ffmpeg_exe, process_alive};
use super::*;
use crate::audio::{slot_labels, SourceReport};
use crate::types::{GameSource, RecorderStatus};

// ---- fixtures ----

fn game(name: &str) -> Game {
    Game {
        id: "manual:test".into(),
        name: name.into(),
        install_dir: PathBuf::from(r"C:\Games\Test"),
        source: GameSource::Manual,
        steam_app_id: None,
    }
}

fn target() -> CaptureTarget {
    CaptureTarget {
        pid: std::process::id(),
        hwnd: 0,
        monitor_index: 0,
        exe: PathBuf::from(r"C:\Games\Test\test.exe"),
        width: 320,
        height: 240,
    }
}

fn settings(clip_seconds: u32, clips_dir: &Path, microphone: bool) -> Settings {
    let mut s = Settings {
        clip_seconds,
        fps: 30,
        clips_dir: Some(clips_dir.to_path_buf()),
        ..Settings::default()
    };
    s.audio.microphone = microphone.then(|| "test-microphone".to_string());
    s
}

type Statuses = Arc<Mutex<Vec<RecorderStatus>>>;

/// A recorder over `root` with the given audio backend, recording `testsrc`.
fn recorder(root: &Path, audio: Arc<dyn AudioBackend>) -> (Recorder, Statuses) {
    recorder_with_modes(root, audio, (CaptureMode::Window, AudioMode::Process))
}

fn recorder_with_modes(
    root: &Path,
    audio: Arc<dyn AudioBackend>,
    modes: (CaptureMode, AudioMode),
) -> (Recorder, Statuses) {
    let statuses: Statuses = Arc::default();
    let sink = statuses.clone();
    let deps = RecorderDeps {
        ffmpeg: ffmpeg_exe(),
        buffer_root: root.to_path_buf(),
        encoder: VideoEncoder::Cpu,
        modes,
    };
    let recorder = Recorder::with_parts(deps, RecordSource::Lavfi, audio, move |s| {
        lock(&sink).push(s)
    });
    (recorder, statuses)
}

fn is_buffering(status: &RecorderStatus) -> bool {
    matches!(status, RecorderStatus::Buffering { .. })
}

/// Collects every ffmpeg the recorder runs, to check none is left at the end.
#[derive(Default)]
struct Pids(Vec<u32>);

impl Pids {
    fn note(&mut self, recorder: &Recorder) {
        let (video, audio) = recorder.pids();
        for pid in video.into_iter().chain(audio) {
            if !self.0.contains(&pid) {
                self.0.push(pid);
            }
        }
    }

    fn assert_all_gone(&self) {
        assert!(!self.0.is_empty(), "no ffmpeg was seen");
        let alive: Vec<u32> = self
            .0
            .iter()
            .copied()
            .filter(|&p| process_alive(p))
            .collect();
        assert!(alive.is_empty(), "ffmpeg still running: {alive:?}");
    }
}

/// Sleeps `secs`, noting pids every 100 ms.
fn record_for(recorder: &Recorder, pids: &mut Pids, secs: f64) {
    let end = Instant::now() + Duration::from_secs_f64(secs);
    while Instant::now() < end {
        pids.note(recorder);
        std::thread::sleep(Duration::from_millis(100));
    }
}

struct Probe {
    duration: f64,
    video: usize,
    audio: usize,
    titles: Vec<String>,
}

/// `ffmpeg -i <clip>` parsed (research Decisions (l)).
fn probe(clip: &Path) -> Probe {
    let out = child::run(
        &ffmpeg_exe(),
        &command::probe_titles_args(clip),
        None,
        Duration::from_secs(30),
    )
    .expect("probe");
    let text = out.stderr;
    let duration = text
        .lines()
        .find_map(|l| l.trim().strip_prefix("Duration: "))
        .and_then(|rest| rest.split(',').next())
        .map(|hms| {
            hms.split(':').fold(0.0, |acc, part| {
                acc * 60.0 + part.trim().parse::<f64>().unwrap_or(0.0)
            })
        })
        .unwrap_or_else(|| panic!("no duration in {text}"));
    let count = |kind: &str| {
        text.lines()
            .filter(|l| l.contains("Stream #") && l.contains(kind))
            .count()
    };
    Probe {
        duration,
        video: count(": Video:"),
        audio: count(": Audio:"),
        titles: command::parse_track_titles(&text),
    }
}

// ---- fake audio: tones through a real named pipe ----

/// Audio that cannot start (video-only recording).
struct NoAudio;

impl AudioBackend for NoAudio {
    fn start(
        &self,
        _: AudioMode,
        _: u32,
        _: AudioSettings,
        _: &str,
        _: Box<dyn Fn(SourceReport) + Send>,
    ) -> Result<Box<dyn AudioHandle>> {
        Err(AppError::InvalidInput("no audio in this test".into()))
    }
}

/// One tone per slot (440 Hz, 660 Hz, ...) written in real time to a named pipe server,
/// like the real capture writes its slots.
struct ToneAudio;

impl AudioBackend for ToneAudio {
    fn start(
        &self,
        mode: AudioMode,
        _: u32,
        settings: AudioSettings,
        pipe: &str,
        on_report: Box<dyn Fn(SourceReport) + Send>,
    ) -> Result<Box<dyn AudioHandle>> {
        let labels = slot_labels(mode, &settings);
        let server = ToneServer::start(pipe, labels.clone())?;
        on_report(SourceReport {
            any_audio: true,
            mic_live: labels.iter().any(|l| l == "Microphone"),
            missing: Vec::new(),
        });
        Ok(Box::new(server))
    }
}

struct PipeHandle(windows::Win32::Foundation::HANDLE);
// SAFETY: a pipe handle may be used from any thread; only the writer thread uses it.
unsafe impl Send for PipeHandle {}

struct ToneServer {
    pipe: String,
    labels: Vec<String>,
    stop: Arc<AtomicBool>,
    failure: Arc<Mutex<Option<String>>>,
    thread: Option<JoinHandle<()>>,
}

impl ToneServer {
    fn start(pipe: &str, labels: Vec<String>) -> Result<ToneServer> {
        use windows::Win32::Storage::FileSystem::PIPE_ACCESS_OUTBOUND;
        use windows::Win32::System::Pipes::{CreateNamedPipeW, PIPE_TYPE_BYTE, PIPE_WAIT};
        let name = windows::core::HSTRING::from(pipe);
        // SAFETY: plain creation of a one-instance outbound pipe; closed by the writer.
        let handle = unsafe {
            CreateNamedPipeW(
                &name,
                PIPE_ACCESS_OUTBOUND,
                PIPE_TYPE_BYTE | PIPE_WAIT,
                1,
                1 << 20,
                0,
                0,
                None,
            )
        };
        if handle.is_invalid() {
            return Err(std::io::Error::last_os_error().into());
        }
        let handle = PipeHandle(handle);
        let stop = Arc::new(AtomicBool::new(false));
        let failure = Arc::new(Mutex::new(None));
        let slots = labels.len();
        let thread = {
            let (stop, failure) = (stop.clone(), failure.clone());
            std::thread::spawn(move || {
                let handle = handle;
                if let Err(message) = write_tones(&handle, slots, &stop) {
                    *lock(&failure) = Some(message);
                }
                // SAFETY: the handle is owned by this thread and closed once.
                unsafe {
                    let _ = windows::Win32::System::Pipes::DisconnectNamedPipe(handle.0);
                    let _ = windows::Win32::Foundation::CloseHandle(handle.0);
                }
            })
        };
        Ok(ToneServer {
            pipe: pipe.to_string(),
            labels,
            stop,
            failure,
            thread: Some(thread),
        })
    }
}

fn write_tones(
    pipe: &PipeHandle,
    slots: usize,
    stop: &AtomicBool,
) -> std::result::Result<(), String> {
    use windows::Win32::Storage::FileSystem::WriteFile;
    use windows::Win32::System::Pipes::ConnectNamedPipe;
    // SAFETY: blocking connect on a handle owned by the caller.
    let connected = unsafe { ConnectNamedPipe(pipe.0, None) };
    if let Err(e) = connected {
        if e.code() != windows::Win32::Foundation::ERROR_PIPE_CONNECTED.to_hresult() {
            return Err(format!("connect: {e}"));
        }
    }
    let begun = Instant::now();
    let mut written: u64 = 0;
    while !stop.load(Ordering::SeqCst) {
        let due = (begun.elapsed().as_secs_f64() * 48_000.0) as u64;
        let mut bytes = Vec::new();
        for frame in written..due {
            for slot in 0..slots {
                let freq = 440.0 + 220.0 * slot as f64;
                let sample = (0.2
                    * (2.0 * std::f64::consts::PI * freq * frame as f64 / 48_000.0).sin())
                    as f32;
                bytes.extend_from_slice(&sample.to_le_bytes());
                bytes.extend_from_slice(&sample.to_le_bytes());
            }
        }
        written = due.max(written);
        let mut data = &bytes[..];
        while !data.is_empty() {
            let mut n = 0u32;
            // SAFETY: `data` outlives the blocking write.
            unsafe { WriteFile(pipe.0, Some(data), Some(&mut n), None) }
                .map_err(|e| format!("write: {e}"))?;
            data = &data[n as usize..];
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    Ok(())
}

impl AudioHandle for ToneServer {
    fn update(&self, settings: AudioSettings) -> bool {
        slot_labels(AudioMode::Process, &settings) == self.labels
    }
    fn failure(&self) -> Option<String> {
        lock(&self.failure).clone()
    }
    fn labels(&self) -> Vec<String> {
        self.labels.clone()
    }
}

impl Drop for ToneServer {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        // Unblocks a writer still waiting for its client.
        let _ = std::fs::OpenOptions::new().read(true).open(&self.pipe);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

// ---- unit tests (no ffmpeg) ----

#[test]
fn events_without_a_recording_are_harmless() {
    let root = tempfile::tempdir().unwrap();
    let (recorder, statuses) = recorder(root.path(), Arc::new(NoAudio));
    assert!(recorder.retarget(target()).is_ok());
    recorder.set_foreground(false);
    recorder.update_audio(AudioSettings::default());
    recorder.stop();
    assert_eq!(recorder.status(), RecorderStatus::Idle);
    assert!(
        lock(&statuses).is_empty(),
        "no status change: {:?}",
        lock(&statuses)
    );
    let clips = root.path().join("clips");
    let err = recorder.save_clip(&settings(30, &clips, false), &root.path().join("thumbs"));
    assert!(matches!(err, Err(AppError::NotRecording)));
}

#[test]
fn start_with_a_missing_ffmpeg_fails_and_leaves_nothing() {
    let root = tempfile::tempdir().unwrap();
    let deps = RecorderDeps {
        ffmpeg: root.path().join("no-ffmpeg.exe"),
        buffer_root: root.path().to_path_buf(),
        encoder: VideoEncoder::Cpu,
        modes: (CaptureMode::Window, AudioMode::Process),
    };
    let recorder = Recorder::with_parts(deps, RecordSource::Lavfi, Arc::new(NoAudio), |_| {});
    let result = recorder.start(game("Hades"), target(), &settings(30, root.path(), false));
    assert!(matches!(result, Err(AppError::Ffmpeg(_))), "{result:?}");
    assert_eq!(recorder.status(), RecorderStatus::Idle);
    assert_eq!(
        std::fs::read_dir(root.path()).unwrap().count(),
        0,
        "buffer folder left behind"
    );
}

#[test]
fn stale_session_folders_are_removed_on_creation() {
    let root = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(root.path().join("session-1-1").join("123")).unwrap();
    std::fs::create_dir_all(root.path().join("keep-me")).unwrap();
    let _recorder = recorder(root.path(), Arc::new(NoAudio));
    assert!(!root.path().join("session-1-1").exists());
    assert!(root.path().join("keep-me").exists());
}

// ---- integration (bundled ffmpeg) ----

#[test]
#[ignore = "runs the bundled ffmpeg for about 13 s"]
fn buffer_rolls() {
    let root = tempfile::tempdir().unwrap();
    let (recorder, _) = recorder(root.path(), Arc::new(NoAudio));
    let mut pids = Pids::default();
    recorder
        .start(game("Hades"), target(), &settings(5, root.path(), false))
        .unwrap();
    assert!(matches!(
        recorder.status(),
        RecorderStatus::Buffering { audio: false, .. }
    ));
    record_for(&recorder, &mut pids, 12.0);
    let dir = recorder.buffer_dir().unwrap();
    let segments = std::fs::read_dir(&dir)
        .unwrap()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().ends_with(".ts"))
        .count();
    println!("{segments} segment files after 12 s");
    assert!(segments <= 11, "{segments} segment files remain");
    assert!(
        segments >= 8,
        "only {segments} segment files: is ffmpeg recording?"
    );
    recorder.stop();
    pids.assert_all_gone();
}

#[test]
#[ignore = "runs the bundled ffmpeg for about 12 s"]
fn save_produces_playable_clip_and_remix_changes_only_mix() {
    let root = tempfile::tempdir().unwrap();
    let clips = root.path().join("clips");
    let thumbs = root.path().join("thumbs");
    let (recorder, statuses) = recorder(&root.path().join("buffer"), Arc::new(ToneAudio));
    let mut pids = Pids::default();
    let s = settings(5, &clips, true);
    recorder.start(game("Hades"), target(), &s).unwrap();
    record_for(&recorder, &mut pids, 8.0);
    assert!(
        lock(&statuses).iter().any(|st| matches!(
            st,
            RecorderStatus::Buffering {
                audio: true,
                mic_live: true,
                ..
            }
        )),
        "{:?}",
        lock(&statuses)
    );
    let saved = recorder.save_clip(&s, &thumbs).unwrap();
    println!("{saved:?}");
    assert!(saved.path.starts_with(clips.join("Hades")));
    assert!(saved
        .path
        .file_name()
        .unwrap()
        .to_string_lossy()
        .starts_with("Hades 20"));
    assert!(saved.size_bytes > 0 && saved.path.is_file());
    assert!(
        saved.thumbnail.as_ref().is_some_and(|t| t.is_file()),
        "thumbnail missing"
    );
    assert!(
        (saved.duration_ms - 5000).abs() <= 1000,
        "duration_ms {}",
        saved.duration_ms
    );
    let labels: Vec<String> = saved.tracks.iter().map(|t| t.label.clone()).collect();
    assert_eq!(labels, ["Game", "Microphone"]);
    assert!(saved.tracks.iter().all(|t| t.in_mix));
    assert_eq!(
        saved.tracks.iter().map(|t| t.index).collect::<Vec<_>>(),
        [1, 2]
    );

    let before = probe(&saved.path);
    println!(
        "duration {:.2} s, {} video, {} audio, titles {:?}",
        before.duration, before.video, before.audio, before.titles
    );
    assert!(
        (before.duration - 5.0).abs() <= 1.0,
        "duration {}",
        before.duration
    );
    assert_eq!((before.video, before.audio), (1, 3));
    assert_eq!(before.titles, labels);
    assert!(
        is_buffering(&recorder.status()),
        "the save stopped the recording"
    );

    remix_clip(&ffmpeg_exe(), &saved.path, &labels, &[1]).unwrap();
    let after = probe(&saved.path);
    assert!(
        (after.duration - before.duration).abs() < 0.1,
        "{} vs {}",
        after.duration,
        before.duration
    );
    assert_eq!((after.video, after.audio), (1, 3));
    assert_eq!(after.titles, labels);
    let leftovers: Vec<_> = std::fs::read_dir(clips.join("Hades"))
        .unwrap()
        .flatten()
        .map(|e| e.file_name())
        .collect();
    assert_eq!(leftovers.len(), 1, "temporary files left: {leftovers:?}");

    recorder.stop();
    pids.assert_all_gone();
}

#[test]
#[ignore = "runs the bundled ffmpeg for about 6 s"]
fn save_short_buffer() {
    let root = tempfile::tempdir().unwrap();
    let (recorder, _) = recorder(&root.path().join("buffer"), Arc::new(ToneAudio));
    let mut pids = Pids::default();
    let s = settings(30, &root.path().join("clips"), false);
    recorder.start(game("Hades"), target(), &s).unwrap();
    record_for(&recorder, &mut pids, 3.0);
    let saved = recorder.save_clip(&s, &root.path().join("thumbs")).unwrap();
    let probed = probe(&saved.path);
    println!(
        "short clip: {:.2} s ({} ms)",
        probed.duration, saved.duration_ms
    );
    assert!(
        (2.0..=4.0).contains(&probed.duration),
        "duration {}",
        probed.duration
    );
    assert_eq!(saved.tracks.len(), 1);
    recorder.stop();
    pids.assert_all_gone();
}

#[test]
#[ignore = "runs the bundled ffmpeg for about 10 s"]
fn save_to_missing_drive_fails_cleanly() {
    let root = tempfile::tempdir().unwrap();
    let (recorder, _) = recorder(&root.path().join("buffer"), Arc::new(NoAudio));
    let mut pids = Pids::default();
    recorder
        .start(game("Hades"), target(), &settings(5, root.path(), false))
        .unwrap();
    record_for(&recorder, &mut pids, 3.0);
    let missing = settings(5, Path::new(r"Q:\nope"), false);
    let result = recorder.save_clip(&missing, &root.path().join("thumbs"));
    assert!(
        matches!(result, Err(AppError::ClipsDirUnavailable(_))),
        "{result:?}"
    );
    assert!(is_buffering(&recorder.status()));
    let saved = recorder
        .save_clip(
            &settings(5, &root.path().join("clips"), false),
            &root.path().join("thumbs"),
        )
        .unwrap();
    assert!(saved.path.is_file());
    assert!(saved.tracks.is_empty(), "video-only clip has no tracks");
    assert_eq!(probe(&saved.path).audio, 0);
    recorder.stop();
    pids.assert_all_gone();
}

#[test]
#[ignore = "runs the bundled ffmpeg for about 6 s"]
fn save_with_unicode_game_name() {
    let root = tempfile::tempdir().unwrap();
    let (recorder, _) = recorder(&root.path().join("buffer"), Arc::new(NoAudio));
    let mut pids = Pids::default();
    let clips = root.path().join("clips");
    let s = settings(5, &clips, false);
    recorder
        .start(game("ELDEN RING™: 東方"), target(), &s)
        .unwrap();
    record_for(&recorder, &mut pids, 3.0);
    let saved = recorder.save_clip(&s, &root.path().join("thumbs")).unwrap();
    assert_eq!(saved.path.parent().unwrap(), clips.join("ELDEN RING™ 東方"));
    assert!(saved
        .path
        .file_name()
        .unwrap()
        .to_string_lossy()
        .starts_with("ELDEN RING™ 東方 20"));
    assert!(saved.path.is_file());
    recorder.stop();
    pids.assert_all_gone();
}

#[test]
#[ignore = "runs the bundled ffmpeg for about 6 s"]
fn save_with_a_path_longer_than_260_characters() {
    let root = tempfile::tempdir().unwrap();
    let (recorder, _) = recorder(&root.path().join("buffer"), Arc::new(ToneAudio));
    let mut pids = Pids::default();
    let clips = root.path().join("c".repeat(100));
    let name = "Long Game Name ".repeat(20);
    let s = settings(5, &clips, false);
    recorder.start(game(&name), target(), &s).unwrap();
    record_for(&recorder, &mut pids, 3.0);
    let result = recorder.save_clip(&s, &root.path().join("thumbs"));
    match &result {
        Ok(saved) => {
            let len = saved.path.as_os_str().len();
            println!("long path saved ({len} chars): {}", saved.path.display());
            assert!(len > 260);
            assert!(saved.path.is_file());
            assert_eq!(probe(&saved.path).audio, 2);
        }
        Err(err) => {
            println!("long path refused: {err}");
            assert!(matches!(err, AppError::ClipsDirUnavailable(_)), "{err:?}");
        }
    }
    assert!(is_buffering(&recorder.status()));
    recorder.stop();
    pids.assert_all_gone();
}

#[test]
#[ignore = "runs the bundled ffmpeg for about 8 s"]
fn overlapping_saves_both_succeed() {
    let root = tempfile::tempdir().unwrap();
    let (recorder, _) = recorder(&root.path().join("buffer"), Arc::new(ToneAudio));
    let recorder = Arc::new(recorder);
    let mut pids = Pids::default();
    let s = settings(5, &root.path().join("clips"), true);
    recorder.start(game("Hades"), target(), &s).unwrap();
    record_for(&recorder, &mut pids, 4.0);
    let saves: Vec<_> = (0..2)
        .map(|_| {
            let (recorder, s, thumbs) = (recorder.clone(), s.clone(), root.path().join("thumbs"));
            std::thread::spawn(move || recorder.save_clip(&s, &thumbs))
        })
        .collect();
    let saved: Vec<SavedClip> = saves
        .into_iter()
        .map(|t| t.join().unwrap().unwrap())
        .collect();
    assert_ne!(saved[0].path, saved[1].path);
    for clip in &saved {
        assert_eq!(probe(&clip.path).audio, 3, "{}", clip.path.display());
    }
    recorder.stop();
    pids.assert_all_gone();
}

#[test]
#[ignore = "runs the bundled ffmpeg for about 10 s"]
fn restart_after_ffmpeg_killed() {
    let root = tempfile::tempdir().unwrap();
    let (recorder, _) = recorder(&root.path().join("buffer"), Arc::new(ToneAudio));
    let mut pids = Pids::default();
    let s = settings(30, &root.path().join("clips"), false);
    recorder.start(game("Hades"), target(), &s).unwrap();
    record_for(&recorder, &mut pids, 3.0);
    let dir = recorder.buffer_dir().unwrap();
    let (Some(video), Some(audio)) = recorder.pids() else {
        panic!("no ffmpeg running")
    };
    let before = super::folder::video_segments(&dir).len();
    terminate(video);

    let deadline = Instant::now() + Duration::from_secs(3);
    let restarted = loop {
        pids.note(&recorder);
        match recorder.pids() {
            (Some(new), _) if new != video && is_buffering(&recorder.status()) => break new,
            _ if Instant::now() > deadline => panic!("video was not restarted within 3 s"),
            _ => std::thread::sleep(Duration::from_millis(50)),
        }
    };
    println!("video {video} killed, restarted as {restarted}");
    assert_eq!(
        recorder.pids().1,
        Some(audio),
        "audio must not restart because of video"
    );
    assert_eq!(
        recorder.buffer_dir().unwrap(),
        dir,
        "buffer and epoch must be kept"
    );
    record_for(&recorder, &mut pids, 3.0);
    let lists = super::folder::video_lists(&dir);
    assert!(lists.len() >= 2, "a second run list: {lists:?}");
    let after = super::folder::video_segments(&dir);
    assert!(after.len() > before, "{} -> {}", before, after.len());
    // A clip across the restart joins.
    let saved = recorder.save_clip(&s, &root.path().join("thumbs")).unwrap();
    assert_eq!(probe(&saved.path).audio, 2);
    recorder.stop();
    pids.assert_all_gone();
}

#[test]
#[ignore = "runs the bundled ffmpeg for about 4 s"]
fn stop_deletes_buffer() {
    let root = tempfile::tempdir().unwrap();
    let (recorder, statuses) = recorder(&root.path().join("buffer"), Arc::new(ToneAudio));
    let mut pids = Pids::default();
    recorder
        .start(game("Hades"), target(), &settings(5, root.path(), true))
        .unwrap();
    record_for(&recorder, &mut pids, 3.0);
    let dir = recorder.buffer_dir().unwrap();
    assert!(dir.is_dir());
    recorder.stop();
    assert!(!dir.exists(), "buffer folder left");
    assert!(!dir.parent().unwrap().exists(), "session folder left");
    assert_eq!(recorder.status(), RecorderStatus::Idle);
    assert_eq!(lock(&statuses).last(), Some(&RecorderStatus::Idle));
    pids.assert_all_gone();
    recorder.stop();
}

#[test]
#[ignore = "runs the bundled ffmpeg for about 4 s"]
fn dropping_the_recorder_stops_everything() {
    let root = tempfile::tempdir().unwrap();
    let mut pids = Pids::default();
    let dir = {
        let (recorder, _) = recorder(&root.path().join("buffer"), Arc::new(ToneAudio));
        recorder
            .start(game("Hades"), target(), &settings(5, root.path(), false))
            .unwrap();
        record_for(&recorder, &mut pids, 2.0);
        recorder.buffer_dir().unwrap()
    };
    assert!(!dir.exists());
    pids.assert_all_gone();
}

#[test]
#[ignore = "runs the bundled ffmpeg for about 8 s"]
fn audio_layout_change_restarts_both_with_a_new_buffer() {
    let root = tempfile::tempdir().unwrap();
    let (recorder, _) = recorder(&root.path().join("buffer"), Arc::new(ToneAudio));
    let mut pids = Pids::default();
    let s = settings(5, &root.path().join("clips"), false);
    recorder.start(game("Hades"), target(), &s).unwrap();
    record_for(&recorder, &mut pids, 2.0);
    let old_dir = recorder.buffer_dir().unwrap();
    let mut with_mic = s.clone();
    with_mic.audio.microphone = Some("test-microphone".into());
    recorder.update_audio(with_mic.audio.clone());
    record_for(&recorder, &mut pids, 3.0);
    assert_ne!(
        recorder.buffer_dir().unwrap(),
        old_dir,
        "buffer not cleared"
    );
    assert!(!old_dir.exists(), "old epoch folder not deleted");
    let saved = recorder
        .save_clip(&with_mic, &root.path().join("thumbs"))
        .unwrap();
    assert_eq!(saved.tracks.len(), 2);
    assert_eq!(probe(&saved.path).audio, 3);
    recorder.stop();
    pids.assert_all_gone();
}

/// Waits up to `secs` for `done`, noting pids.
fn wait_for(
    recorder: &Recorder,
    pids: &mut Pids,
    secs: u64,
    done: impl Fn(&Recorder) -> bool,
) -> bool {
    let deadline = Instant::now() + Duration::from_secs(secs);
    while Instant::now() < deadline {
        pids.note(recorder);
        if done(recorder) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    false
}

#[test]
#[ignore = "runs the bundled ffmpeg for about 10 s"]
fn retarget_restarts_only_video_and_keeps_the_buffer() {
    let root = tempfile::tempdir().unwrap();
    let (recorder, _) = recorder(&root.path().join("buffer"), Arc::new(ToneAudio));
    let mut pids = Pids::default();
    let s = settings(30, &root.path().join("clips"), false);
    recorder.start(game("Hades"), target(), &s).unwrap();
    record_for(&recorder, &mut pids, 3.0);
    let (dir, (Some(video), audio)) = (recorder.buffer_dir().unwrap(), recorder.pids()) else {
        panic!()
    };
    // The same target again changes nothing.
    recorder.retarget(target()).unwrap();
    record_for(&recorder, &mut pids, 0.5);
    assert_eq!(recorder.pids().0, Some(video));
    // A size change restarts video only.
    let mut resized = target();
    (resized.width, resized.height) = (640, 360);
    recorder.retarget(resized).unwrap();
    assert!(wait_for(&recorder, &mut pids, 5, |r| r
        .pids()
        .0
        .is_some_and(|p| p != video)));
    assert_eq!(recorder.pids().1, audio);
    assert_eq!(recorder.buffer_dir().unwrap(), dir);
    record_for(&recorder, &mut pids, 3.0);
    let saved = recorder.save_clip(&s, &root.path().join("thumbs")).unwrap();
    println!("clip across a retarget: {} ms", saved.duration_ms);
    assert!(saved.duration_ms >= 5000, "{} ms", saved.duration_ms);
    assert_eq!(probe(&saved.path).audio, 2);
    recorder.stop();
    pids.assert_all_gone();
}

#[test]
#[ignore = "runs the bundled ffmpeg for about 10 s"]
fn monitor_mode_pauses_video_in_the_background() {
    let root = tempfile::tempdir().unwrap();
    let (recorder, statuses) = recorder_with_modes(
        &root.path().join("buffer"),
        Arc::new(ToneAudio),
        (CaptureMode::Monitor, AudioMode::System),
    );
    let mut pids = Pids::default();
    let s = settings(30, &root.path().join("clips"), false);
    recorder.start(game("Hades"), target(), &s).unwrap();
    record_for(&recorder, &mut pids, 3.0);
    let (Some(video), Some(audio)) = recorder.pids() else {
        panic!("not recording")
    };
    recorder.set_foreground(false);
    assert!(wait_for(&recorder, &mut pids, 5, |r| r.pids().0.is_none()));
    assert!(matches!(recorder.status(), RecorderStatus::Paused { .. }));
    assert!(!process_alive(video));
    record_for(&recorder, &mut pids, 1.0);
    recorder.set_foreground(true);
    assert!(wait_for(&recorder, &mut pids, 5, |r| r.pids().0.is_some()
        && is_buffering(&r.status())));
    assert_eq!(
        recorder.pids().1,
        Some(audio),
        "audio keeps running through a pause"
    );
    record_for(&recorder, &mut pids, 2.0);
    let saved = recorder.save_clip(&s, &root.path().join("thumbs")).unwrap();
    assert_eq!(
        saved
            .tracks
            .iter()
            .map(|t| t.label.as_str())
            .collect::<Vec<_>>(),
        ["System sound"]
    );
    assert!(lock(&statuses)
        .iter()
        .any(|st| matches!(st, RecorderStatus::Paused { .. })));
    recorder.stop();
    pids.assert_all_gone();
}

#[test]
#[ignore = "runs the bundled ffmpeg for about 8 s"]
fn audio_crash_restarts_both_in_a_new_buffer() {
    let root = tempfile::tempdir().unwrap();
    let (recorder, _) = recorder(&root.path().join("buffer"), Arc::new(ToneAudio));
    let mut pids = Pids::default();
    let s = settings(30, &root.path().join("clips"), true);
    recorder.start(game("Hades"), target(), &s).unwrap();
    record_for(&recorder, &mut pids, 2.0);
    let (dir, (Some(video), Some(audio))) = (recorder.buffer_dir().unwrap(), recorder.pids())
    else {
        panic!()
    };
    terminate(audio);
    let restarted = wait_for(&recorder, &mut pids, 5, |r| {
        matches!(r.pids(), (Some(v), Some(a)) if v != video && a != audio)
            && matches!(r.status(), RecorderStatus::Buffering { audio: true, .. })
    });
    assert!(
        restarted,
        "both processes were not restarted: {:?}",
        recorder.pids()
    );
    assert_ne!(recorder.buffer_dir().unwrap(), dir, "new epoch, new buffer");
    record_for(&recorder, &mut pids, 3.0);
    let saved = recorder.save_clip(&s, &root.path().join("thumbs")).unwrap();
    assert_eq!(probe(&saved.path).audio, 3);
    recorder.stop();
    pids.assert_all_gone();
}

#[test]
#[ignore = "runs the bundled ffmpeg for about 5 s"]
fn starting_again_replaces_the_session() {
    let root = tempfile::tempdir().unwrap();
    let (recorder, _) = recorder(&root.path().join("buffer"), Arc::new(ToneAudio));
    let mut pids = Pids::default();
    let s = settings(5, &root.path().join("clips"), false);
    recorder.start(game("Hades"), target(), &s).unwrap();
    record_for(&recorder, &mut pids, 2.0);
    let (first_dir, first) = (recorder.buffer_dir().unwrap(), recorder.pids());
    recorder.start(game("Celeste"), target(), &s).unwrap();
    record_for(&recorder, &mut pids, 2.0);
    assert!(!first_dir.exists(), "the first session's buffer was kept");
    assert!(
        first.0.is_some_and(|p| !process_alive(p)) && first.1.is_some_and(|p| !process_alive(p))
    );
    assert!(
        matches!(recorder.status(), RecorderStatus::Buffering { ref game, .. } if game.name == "Celeste")
    );
    recorder.stop();
    pids.assert_all_gone();
}

/// Ends a process this test started, as a crash would.
fn terminate(pid: u32) {
    use windows::Win32::System::Threading::{OpenProcess, TerminateProcess, PROCESS_TERMINATE};
    // SAFETY: `pid` is an ffmpeg this test's recorder started; the handle is closed.
    unsafe {
        let process = OpenProcess(PROCESS_TERMINATE, false, pid).expect("open ffmpeg");
        TerminateProcess(process, 1).expect("terminate ffmpeg");
        let _ = windows::Win32::Foundation::CloseHandle(process);
    }
}
