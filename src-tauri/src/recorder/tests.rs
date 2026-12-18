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
use super::supervisor::View;
use super::*;
use crate::audio::{slot_labels, SourceReport};
use crate::encoder::RateControl;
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
    recorder_with_encoder(root, audio, modes, VideoEncoder::Cpu)
}

/// With a hardware `encoder` the test source's video process fails at once (see
/// `supervisor::test_source_args`).
fn recorder_with_encoder(
    root: &Path,
    audio: Arc<dyn AudioBackend>,
    modes: (CaptureMode, AudioMode),
    encoder: VideoEncoder,
) -> (Recorder, Statuses) {
    recorder_with_source(root, audio, modes, encoder, RecordSource::Lavfi)
}

fn recorder_with_source(
    root: &Path,
    audio: Arc<dyn AudioBackend>,
    modes: (CaptureMode, AudioMode),
    encoder: VideoEncoder,
    source: RecordSource,
) -> (Recorder, Statuses) {
    let statuses: Statuses = Arc::default();
    let sink = statuses.clone();
    let deps = RecorderDeps {
        ffmpeg: ffmpeg_exe(),
        buffer_root: root.to_path_buf(),
        encoder,
        rate_control: RateControl::Quality,
        modes,
        quality_reprobe: None,
        path: crate::encoder::InputPath::Direct,
        remember: None,
    };
    let recorder = Recorder::with_parts(deps, source, audio, move |s| {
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
            muted: Vec::new(),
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
        rate_control: RateControl::Constant,
        modes: (CaptureMode::Window, AudioMode::Process),
        quality_reprobe: None,
        path: crate::encoder::InputPath::Direct,
        remember: None,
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

/// Switching FFmpeg while the app runs: until the encoders of the new FFmpeg are chosen no
/// recording starts (a clear error, never the old encoder against the new exe); afterwards
/// sessions, saves and exports use the new FFmpeg and its encoder choice, and what the old
/// FFmpeg proved (CPU fallback, constant-bitrate fallback, quality re-probe) is forgotten.
#[test]
fn switching_ffmpeg_uses_the_new_exe_and_its_encoder_choice_from_the_next_start() {
    let root = tempfile::tempdir().unwrap();
    let (recorder, old_reprobes) = reprobing_recorder(root.path(), true, false);
    *lock(&recorder.inner.stepped) = Some((VideoEncoder::Cpu, crate::encoder::InputPath::Download));
    recorder.inner.constant_fallback.store(true, Ordering::SeqCst);
    assert_eq!(recorder.encoder_choice(), (VideoEncoder::Cpu, RateControl::Constant));

    let new_exe = root.path().join("new-ffmpeg.exe");
    recorder.begin_ffmpeg_switch(&new_exe);
    assert_eq!(recorder.ffmpeg(), new_exe);
    let err = recorder.start(game("Hades"), target(), &settings(30, root.path(), false));
    match err {
        Err(AppError::RecordingOff(m)) => assert_eq!(m, SWITCHING_MESSAGE),
        other => panic!("{other:?}"),
    }
    // Nothing of the old choice runs meanwhile.
    recorder.reprobe_when_idle();
    std::thread::sleep(Duration::from_millis(50));
    assert_eq!(old_reprobes.load(Ordering::SeqCst), 0);

    recorder.finish_ffmpeg_switch(Some(EncoderSetup {
        ffmpeg: new_exe.clone(),
        encoder: VideoEncoder::Qsv,
        rate_control: RateControl::Quality,
        path: crate::encoder::InputPath::Direct,
        quality_reprobe: None,
        remember: None,
    }));
    assert_eq!(recorder.ffmpeg(), new_exe);
    assert_eq!(recorder.encoder_choice(), (VideoEncoder::Qsv, RateControl::Quality));
    // The new exe does not exist here: the start reaches it (an FFmpeg error, not the
    // switching message).
    let err = recorder.start(game("Hades"), target(), &settings(30, root.path(), false));
    assert!(matches!(err, Err(AppError::Ffmpeg(_))), "{err:?}");
}

/// A step that began with the old FFmpeg must not write its choice over the new FFmpeg's.
#[test]
fn switching_ffmpeg_retires_the_old_choices_cache_writes() {
    use crate::encoder::{Choice, InputPath};
    let root = tempfile::tempdir().unwrap();
    let retired = Arc::new(AtomicBool::new(false));
    let deps = RecorderDeps {
        ffmpeg: ffmpeg_exe(),
        buffer_root: root.path().join("buffer"),
        encoder: VideoEncoder::Nvenc,
        rate_control: RateControl::Quality,
        path: InputPath::Direct,
        remember: Some(RememberChoice {
            write: Arc::new(|_: &Choice| {}),
            probe: Arc::new(|_: &Choice| Ok(())),
            retired: retired.clone(),
        }),
        modes: (CaptureMode::Window, AudioMode::Process),
        quality_reprobe: None,
    };
    let recorder = Recorder::with_parts(deps, RecordSource::Lavfi, Arc::new(ToneAudio), |_| {});
    assert!(!retired.load(Ordering::SeqCst));
    recorder.begin_ffmpeg_switch(&root.path().join("new-ffmpeg.exe"));
    assert!(retired.load(Ordering::SeqCst));
}

/// No encoder works with the new FFmpeg: recording stays off with a message saying so.
#[test]
fn switching_to_an_ffmpeg_without_a_working_encoder_says_so_at_the_next_start() {
    let root = tempfile::tempdir().unwrap();
    let (recorder, _) = reprobing_recorder(root.path(), true, false);
    recorder.begin_ffmpeg_switch(&root.path().join("other.exe"));
    recorder.finish_ffmpeg_switch(None);
    match recorder.start(game("Hades"), target(), &settings(30, root.path(), false)) {
        Err(AppError::RecordingOff(m)) => assert_eq!(m, NO_ENCODER_WITH_THIS_FFMPEG),
        other => panic!("{other:?}"),
    }
    assert_eq!(recorder.status(), RecorderStatus::Idle);
    // Exports fall back to the CPU encoder at constant bitrate.
    assert_eq!(recorder.encoder_choice(), (VideoEncoder::Cpu, RateControl::Constant));
}

#[test]
fn a_save_while_a_start_replaces_the_session_says_the_recording_is_restarting() {
    match no_session_error(true) {
        AppError::RecordingOff(message) => assert_eq!(message, RESTARTING_MESSAGE),
        other => panic!("{other:?}"),
    }
    assert!(matches!(no_session_error(false), AppError::NotRecording));
}

/// A recorder that chose constant bitrate after a transient quality-probe failure, with a
/// re-probe answering `works` and counting its calls. With `hold`, the re-probe runs until it
/// is cancelled (and then still answers `works`, which must be ignored).
fn reprobing_recorder(root: &Path, works: bool, hold: bool) -> (Recorder, Arc<std::sync::atomic::AtomicU32>) {
    reprobing_recorder_with(root.join("no-ffmpeg.exe"), root, works, hold)
}

fn reprobing_recorder_with(
    ffmpeg: PathBuf,
    root: &Path,
    works: bool,
    hold: bool,
) -> (Recorder, Arc<std::sync::atomic::AtomicU32>) {
    let calls = Arc::new(std::sync::atomic::AtomicU32::new(0));
    let counter = calls.clone();
    let deps = RecorderDeps {
        ffmpeg,
        buffer_root: root.to_path_buf(),
        encoder: VideoEncoder::Nvenc,
        rate_control: RateControl::Constant,
        modes: (CaptureMode::Window, AudioMode::Process),
        path: crate::encoder::InputPath::Direct,
        remember: None,
        quality_reprobe: Some(Arc::new(move |cancel: &AtomicBool| {
            counter.fetch_add(1, Ordering::SeqCst);
            if hold {
                let deadline = Instant::now() + Duration::from_secs(10);
                while !cancel.load(Ordering::SeqCst) && Instant::now() < deadline {
                    std::thread::sleep(Duration::from_millis(5));
                }
            }
            works
        })),
    };
    (Recorder::with_parts(deps, RecordSource::Lavfi, Arc::new(NoAudio), |_| {}), calls)
}

fn wait_until_true(what: impl Fn() -> bool) -> bool {
    let deadline = Instant::now() + Duration::from_secs(5);
    while !what() {
        if Instant::now() > deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    true
}

fn probe_running(recorder: &Recorder) -> bool {
    lock(&recorder.inner.reprobe).as_ref().is_some_and(|run| !run.thread.is_finished())
}

#[test]
fn a_transient_quality_probe_failure_is_probed_again_when_idle_and_applies_from_the_next_start() {
    let root = tempfile::tempdir().unwrap();
    let (recorder, calls) = reprobing_recorder(root.path(), true, false);
    assert_eq!(recorder.next_rate_control(), RateControl::Constant);
    recorder.reprobe_when_idle();
    assert!(wait_until_true(|| recorder.next_rate_control() == RateControl::Quality));
    // Once it worked it is not probed again.
    recorder.reprobe_when_idle();
    std::thread::sleep(Duration::from_millis(50));
    assert_eq!(calls.load(Ordering::SeqCst), 1);
}

#[test]
fn a_quality_re_probe_that_fails_again_keeps_constant_bitrate_and_tries_at_the_next_stop() {
    let root = tempfile::tempdir().unwrap();
    let (recorder, calls) = reprobing_recorder(root.path(), false, false);
    recorder.reprobe_when_idle();
    assert!(wait_until_true(|| calls.load(Ordering::SeqCst) == 1 && !probe_running(&recorder)));
    assert_eq!(recorder.next_rate_control(), RateControl::Constant);
    recorder.reprobe_when_idle();
    assert!(wait_until_true(|| calls.load(Ordering::SeqCst) == 2));
}

#[test]
fn only_one_quality_re_probe_runs_at_a_time() {
    let root = tempfile::tempdir().unwrap();
    let (recorder, calls) = reprobing_recorder(root.path(), false, true);
    recorder.reprobe_when_idle();
    assert!(wait_until_true(|| calls.load(Ordering::SeqCst) == 1));
    recorder.reprobe_when_idle();
    std::thread::sleep(Duration::from_millis(50));
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    recorder.stop();
    assert!(!probe_running(&recorder), "stop cancels the probe and waits for it");
}

#[test]
#[ignore = "runs the bundled ffmpeg for about 2 s"]
fn no_quality_re_probe_runs_while_a_recording_is_active() {
    let root = tempfile::tempdir().unwrap();
    let (recorder, calls) = reprobing_recorder_with(ffmpeg_exe(), &root.path().join("buffer"), true, false);
    let s = settings(30, &root.path().join("clips"), false);
    recorder.start(game("Skyward Test"), target(), &s).unwrap();
    recorder.reprobe_when_idle();
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(calls.load(Ordering::SeqCst), 0, "no probe while the live encoder runs");
    recorder.stop();
    recorder.reprobe_when_idle();
    assert!(wait_until_true(|| calls.load(Ordering::SeqCst) == 1));
}

#[test]
fn a_start_during_a_quality_re_probe_cancels_it_first_and_ignores_its_result() {
    let root = tempfile::tempdir().unwrap();
    let (recorder, calls) = reprobing_recorder(root.path(), true, true);
    recorder.reprobe_when_idle();
    assert!(wait_until_true(|| calls.load(Ordering::SeqCst) == 1 && probe_running(&recorder)));
    let begun = Instant::now();
    // The ffmpeg is missing, so the start itself fails; the probe must be gone before it.
    let _ = recorder.start(game("Skyward Test"), target(), &settings(30, &root.path().join("clips"), false));
    assert!(begun.elapsed() < Duration::from_secs(2), "the start waited only for the cancel");
    assert!(!probe_running(&recorder));
    assert_eq!(
        recorder.next_rate_control(),
        RateControl::Constant,
        "a cancelled probe proves nothing"
    );
}

#[test]
fn a_proven_constant_fallback_wins_over_a_restored_quality_mode() {
    let root = tempfile::tempdir().unwrap();
    let (recorder, _) = reprobing_recorder(root.path(), true, false);
    recorder.inner.quality_restored.store(true, Ordering::SeqCst);
    recorder.inner.constant_fallback.store(true, Ordering::SeqCst);
    assert_eq!(recorder.next_rate_control(), RateControl::Constant);
}

#[test]
#[ignore = "runs the bundled ffmpeg for about 4 s"]
fn a_monitor_capture_started_in_the_background_records_no_video_until_the_game_is_in_front() {
    let root = tempfile::tempdir().unwrap();
    let (recorder, _) = recorder_with_modes(
        &root.path().join("buffer"),
        Arc::new(ToneAudio),
        (CaptureMode::Monitor, AudioMode::Process),
    );
    let mut pids = Pids::default();
    let s = settings(30, &root.path().join("clips"), false);
    recorder
        .start_with_foreground(game("Skyward Test"), target(), &s, false)
        .unwrap();
    assert!(matches!(recorder.status(), RecorderStatus::Paused { .. }), "{:?}", recorder.status());
    record_for(&recorder, &mut pids, 1.5);
    assert_eq!(recorder.pids().0, None, "no video process while the game is in the background");
    recorder.set_foreground(true);
    assert!(wait_for(&recorder, &mut pids, 3, |r| r.pids().0.is_some() && is_buffering(&r.status())));
    recorder.stop();
    pids.assert_all_gone();
}

/// Desktop capture on a recorder set up for window capture: system sound, never paused by a
/// game in the background, and a save filed under the name the engine gives it.
#[test]
#[ignore = "runs the bundled ffmpeg for about 5 s"]
fn a_desktop_session_records_system_sound_ignores_the_foreground_and_files_clips_by_name() {
    let root = tempfile::tempdir().unwrap();
    let (recorder, _) = recorder(&root.path().join("buffer"), Arc::new(ToneAudio));
    let mut pids = Pids::default();
    let clips = root.path().join("clips");
    let s = settings(30, &clips, false);
    let desktop = DesktopStatus { monitor_missing: true };
    recorder.start_desktop(target(), desktop.clone(), &s).unwrap();
    assert!(wait_for(&recorder, &mut pids, 3, |r| matches!(
        r.status(),
        RecorderStatus::Buffering { desktop: Some(ref d), ref game, .. } if *d == desktop && game.id == "desktop"
    )), "{:?}", recorder.status());
    recorder.set_foreground(false);
    record_for(&recorder, &mut pids, 2.5);
    assert!(recorder.pids().0.is_some(), "a game in the background does not pause the desktop");
    assert!(is_buffering(&recorder.status()));
    let saved = recorder
        .save_clip_as(&s, Some(&root.path().join("thumbs")), Some("Ember Run"))
        .unwrap();
    assert_eq!(saved.path.parent(), Some(clips.join("Ember Run").as_path()));
    assert_eq!(
        saved.tracks.iter().map(|t| t.label.as_str()).collect::<Vec<_>>(),
        ["System sound"]
    );
    let saved = recorder.save_clip(&s, &root.path().join("thumbs")).unwrap();
    assert_eq!(saved.path.parent(), Some(clips.join("Desktop").as_path()));
    recorder.stop();
    pids.assert_all_gone();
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

fn view(buffer: &Path) -> Mutex<View> {
    Mutex::new(View {
        game: game("Hades"),
        buffer: buffer.to_path_buf(),
        labels: Vec::new(),
        keep_seconds: 30,
        saves: 0,
        video_pid: None,
        audio_pid: None,
        ended: false,
        video_down_since: None,
        delete_when_saved: None,
        audio_gave_up: false,
    })
}

#[test]
fn the_last_running_save_deletes_an_ended_sessions_buffer() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("session-1-1");
    std::fs::create_dir_all(dir.join("100")).unwrap();
    std::fs::write(dir.join("100").join("v_000001.ts"), b"x").unwrap();
    let view = view(&dir.join("100"));
    lock(&view).saves = 2;
    let (first, second) = (SaveGuard(&view), SaveGuard(&view));
    release_buffer(&view, dir.clone());
    assert!(dir.exists(), "deleted under running saves");
    assert!(lock(&view).ended, "no new save may begin");
    drop(first);
    assert!(dir.exists(), "deleted while a save still runs");
    drop(second);
    // Deleted on a background thread, so the save does not wait for it.
    let deadline = Instant::now() + Duration::from_secs(5);
    while dir.exists() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(!dir.exists(), "the last save must delete the buffer");
}

#[test]
fn an_ended_sessions_buffer_without_saves_is_deleted_at_once() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("session-1-2");
    std::fs::create_dir_all(&dir).unwrap();
    let view = view(&dir);
    release_buffer(&view, dir.clone());
    assert!(!dir.exists());
}

#[test]
fn no_save_can_begin_once_the_session_has_ended() {
    let root = tempfile::tempdir().unwrap();
    let view = view(root.path());
    assert!(register_save(&view).is_ok());
    lock(&view).saves = 0;
    release_buffer(&view, root.path().join("gone"));
    assert!(matches!(register_save(&view), Err(AppError::NotRecording)));
    assert_eq!(lock(&view).saves, 0);
}

#[test]
fn housekeeping_deletes_a_large_backlog_in_capped_rounds() {
    use super::supervisor::{delete_round, DELETES_PER_ROUND};
    let root = tempfile::tempdir().unwrap();
    let victims: Vec<PathBuf> = (0..100)
        .map(|n| {
            let path = root.path().join(format!("v_{n:06}.ts"));
            std::fs::write(&path, b"x").unwrap();
            path
        })
        .collect();
    let remaining = || victims.iter().filter(|p| p.exists()).count();
    let view = view(root.path());
    // A save in progress, or a clip length changed since the victims were chosen: nothing.
    lock(&view).saves = 1;
    assert_eq!(delete_round(&view, 30, &victims), 0);
    lock(&view).saves = 0;
    assert_eq!(delete_round(&view, 5, &victims), 0);
    assert_eq!(remaining(), 100);
    // One round deletes at most the cap; later rounds (re-choosing what is left) finish.
    assert_eq!(delete_round(&view, 30, &victims), DELETES_PER_ROUND);
    assert_eq!(remaining(), 100 - DELETES_PER_ROUND);
    let mut rounds = 1;
    while remaining() > 0 {
        let left: Vec<PathBuf> = victims.iter().filter(|p| p.exists()).cloned().collect();
        assert!(delete_round(&view, 30, &left) <= DELETES_PER_ROUND);
        rounds += 1;
        assert!(rounds <= 10, "backlog not worked off");
    }
    assert_eq!(rounds, 100_usize.div_ceil(DELETES_PER_ROUND));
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

    remix_clip(&ffmpeg_exe(), &saved.path, &labels, &[1], false).unwrap();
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
    // Both saves must be inside the save path at the same moment to get through.
    let gate = Arc::new(save::SaveGate::rendezvous(2));
    recorder.gate_next_saves(gate.clone(), 2);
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
    recorder.disarm_save_gate();
    assert!(!gate.timed_out(), "the saves did not overlap");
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
    assert!(wait_for(&recorder, &mut pids, 5, |r| r.pids().0.is_none()
        && matches!(r.status(), RecorderStatus::Paused { .. })));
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

/// Audio whose first `fails` starts fail, then tones.
struct FlakyAudio {
    fails: Mutex<u32>,
}

impl AudioBackend for FlakyAudio {
    fn start(
        &self,
        mode: AudioMode,
        pid: u32,
        settings: AudioSettings,
        pipe: &str,
        on_report: Box<dyn Fn(SourceReport) + Send>,
    ) -> Result<Box<dyn AudioHandle>> {
        {
            let mut fails = lock(&self.fails);
            if *fails > 0 {
                *fails -= 1;
                return Err(AppError::InvalidInput("not yet".into()));
            }
        }
        ToneAudio.start(mode, pid, settings, pipe, on_report)
    }
}

/// Audio that reports labels other than the slot layout of its settings.
struct MislabeledAudio;

impl AudioBackend for MislabeledAudio {
    fn start(
        &self,
        _: AudioMode,
        _: u32,
        _: AudioSettings,
        pipe: &str,
        _: Box<dyn Fn(SourceReport) + Send>,
    ) -> Result<Box<dyn AudioHandle>> {
        Ok(Box::new(ToneServer::start(
            pipe,
            vec!["Game".into(), "Extra".into(), "More".into()],
        )?))
    }
}

fn session_dir(recorder: &Recorder) -> PathBuf {
    recorder
        .buffer_dir()
        .unwrap()
        .parent()
        .unwrap()
        .to_path_buf()
}

/// Starts a save held open by a gate (after it chose its segments), runs `interrupt`
/// while it is held, checks the buffer survives, releases it, and returns the clip.
fn save_held_open_across(
    recorder: &Arc<Recorder>,
    s: &Settings,
    thumbs: PathBuf,
    interrupt: impl FnOnce(),
) -> SavedClip {
    let dir = session_dir(recorder);
    let gate = Arc::new(save::SaveGate::hold());
    recorder.gate_next_saves(gate.clone(), 1);
    let save = {
        let (recorder, s) = (recorder.clone(), s.clone());
        std::thread::spawn(move || recorder.save_clip(&s, &thumbs))
    };
    // Fail, not hang, if the save never reaches the gate.
    let deadline = Instant::now() + Duration::from_secs(15);
    while !gate.wait_arrived(1, Duration::from_millis(100)) {
        if save.is_finished() || Instant::now() > deadline {
            recorder.disarm_save_gate();
            gate.release();
            panic!(
                "the save did not reach the gate: {:?}",
                save.join().map(|r| r.err())
            );
        }
    }
    interrupt();
    assert!(dir.exists(), "the buffer was deleted under a running save");
    gate.release();
    let saved = save
        .join()
        .unwrap()
        .expect("the save in progress must succeed");
    let deadline = Instant::now() + Duration::from_secs(5);
    while dir.exists() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(
        !dir.exists(),
        "the buffer must be deleted once the save is done"
    );
    saved
}

#[test]
#[ignore = "runs the bundled ffmpeg for about 8 s"]
fn a_save_in_progress_survives_stop() {
    let root = tempfile::tempdir().unwrap();
    let (recorder, _) = recorder(&root.path().join("buffer"), Arc::new(ToneAudio));
    let recorder = Arc::new(recorder);
    let mut pids = Pids::default();
    let s = settings(5, &root.path().join("clips"), true);
    recorder.start(game("Hades"), target(), &s).unwrap();
    record_for(&recorder, &mut pids, 4.0);
    let saved = save_held_open_across(&recorder, &s, root.path().join("thumbs"), || {
        let begun = Instant::now();
        recorder.stop();
        println!("stop took {:?} with a save held open", begun.elapsed());
        assert!(
            begun.elapsed() < Duration::from_secs(5),
            "stop waited for the save"
        );
        pids.assert_all_gone();
    });
    let probed = probe(&saved.path);
    assert!(probed.duration >= 3.0, "{}", probed.duration);
    assert_eq!(probed.audio, 3);
}

#[test]
#[ignore = "runs the bundled ffmpeg for about 8 s"]
fn a_save_in_progress_survives_a_replacing_start() {
    let root = tempfile::tempdir().unwrap();
    let (recorder, _) = recorder(&root.path().join("buffer"), Arc::new(ToneAudio));
    let recorder = Arc::new(recorder);
    let mut pids = Pids::default();
    let s = settings(5, &root.path().join("clips"), false);
    recorder.start(game("Hades"), target(), &s).unwrap();
    record_for(&recorder, &mut pids, 4.0);
    let saved = save_held_open_across(&recorder, &s, root.path().join("thumbs"), || {
        recorder.start(game("Celeste"), target(), &s).unwrap();
    });
    assert!(saved
        .path
        .starts_with(root.path().join("clips").join("Hades")));
    assert_eq!(probe(&saved.path).audio, 2);
    assert!(is_buffering(&recorder.status()));
    record_for(&recorder, &mut pids, 0.5);
    recorder.stop();
    pids.assert_all_gone();
}

/// A shell that counts restart notices and ignores the rest.
#[derive(Default)]
struct RestartShell {
    restarts: std::sync::atomic::AtomicU32,
}

impl crate::engine::Shell for RestartShell {
    fn status_changed(&self, _: &RecorderStatus) {}
    fn theme_changed(&self, _: &crate::types::Theme) {}
    fn recording_stopped(&self, _: &str) {}
    fn recording_restarted(&self) {
        self.restarts.fetch_add(1, Ordering::SeqCst);
    }
}

#[test]
#[ignore = "runs the bundled ffmpeg for about 8 s"]
fn a_save_in_progress_finishes_on_the_old_footage_when_video_settings_restart_the_recording() {
    use crate::engine::Engine;
    use crate::types::DetectEvent;
    let root = tempfile::tempdir().unwrap();
    let (recorder, _) = recorder(&root.path().join("buffer"), Arc::new(ToneAudio));
    let shell = Arc::new(RestartShell::default());
    let current = Arc::new(Mutex::new(Settings {
        setup_complete: true,
        ..settings(5, &root.path().join("clips"), false)
    }));
    let source = current.clone();
    let engine = Engine::new(
        shell.clone(),
        Arc::new(move || lock(&source).clone()),
        Arc::new(|_: &Game| crate::theme::default_theme()),
    );
    engine.set_recorder(recorder);
    engine.on_detect(DetectEvent::GameStarted {
        game: game("Skyward Test"),
        target: target(),
    });
    let recorder = engine.recorder().unwrap();
    let mut pids = Pids::default();
    record_for(recorder, &mut pids, 4.0);
    let old_session = session_dir(recorder);

    // A save picks its segments and is held there.
    let gate = Arc::new(save::SaveGate::hold());
    recorder.gate_next_saves(gate.clone(), 1);
    let save = {
        let (engine, s) = (engine.clone(), lock(&current).clone());
        let thumbs = root.path().join("thumbs");
        std::thread::spawn(move || engine.save_clip(&s, Some(&thumbs)))
    };
    assert!(gate.wait_arrived(1, Duration::from_secs(15)), "the save never chose its segments");

    // The frame rate changes meanwhile: the recording restarts at once, in a new session.
    let previous = lock(&current).clone();
    let next = Settings {
        fps: 60,
        ..previous.clone()
    };
    *lock(&current) = next.clone();
    engine.settings_changed(&previous, &next);
    assert_eq!(shell.restarts.load(Ordering::SeqCst), 1);
    assert_ne!(session_dir(recorder), old_session, "a new session (and buffer)");
    assert!(old_session.exists(), "the old buffer stays while the save reads it");

    // The save finishes on the old footage, then the old buffer goes.
    gate.release();
    let (_, saved) = save.join().unwrap().expect("the save in progress must succeed");
    assert!(saved.duration_ms >= 3000, "{} ms", saved.duration_ms);
    assert!(probe(&saved.path).duration >= 3.0);
    let deadline = Instant::now() + Duration::from_secs(5);
    while old_session.exists() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(!old_session.exists(), "the old buffer is deleted after the save");
    record_for(recorder, &mut pids, 1.5);
    assert!(is_buffering(&recorder.status()));
    engine.shutdown();
    pids.assert_all_gone();
}

#[test]
#[ignore = "runs the bundled ffmpeg for about 6 s"]
fn retarget_after_a_fallback_and_a_pause_records_again() {
    let root = tempfile::tempdir().unwrap();
    let (recorder, _) = recorder(&root.path().join("buffer"), Arc::new(ToneAudio));
    let mut pids = Pids::default();
    let s = settings(5, &root.path().join("clips"), false);
    recorder.start(game("Hades"), target(), &s).unwrap();
    record_for(&recorder, &mut pids, 1.0);
    recorder.force_monitor_fallback();
    record_for(&recorder, &mut pids, 1.0);
    recorder.set_foreground(false);
    assert!(wait_for(&recorder, &mut pids, 5, |r| matches!(
        r.status(),
        RecorderStatus::Paused { .. }
    ) && r
        .pids()
        .0
        .is_none()));
    let mut resized = target();
    resized.width = 640;
    recorder.retarget(resized).unwrap();
    assert!(
        wait_for(&recorder, &mut pids, 5, |r| is_buffering(&r.status())
            && r.pids().0.is_some()),
        "stuck in {:?} with pids {:?}",
        recorder.status(),
        recorder.pids()
    );
    recorder.stop();
    pids.assert_all_gone();
}

#[test]
#[ignore = "runs the bundled ffmpeg for about 6 s"]
fn system_audio_survives_a_new_game_process_with_its_buffer() {
    let root = tempfile::tempdir().unwrap();
    let (recorder, _) = recorder_with_modes(
        &root.path().join("buffer"),
        Arc::new(ToneAudio),
        (CaptureMode::Window, AudioMode::System),
    );
    let mut pids = Pids::default();
    let s = settings(30, &root.path().join("clips"), false);
    recorder.start(game("Hades"), target(), &s).unwrap();
    record_for(&recorder, &mut pids, 2.0);
    let (dir, (Some(video), audio)) = (recorder.buffer_dir().unwrap(), recorder.pids()) else {
        panic!()
    };
    let mut relaunched = target();
    relaunched.pid += 1;
    recorder.retarget(relaunched).unwrap();
    assert!(wait_for(&recorder, &mut pids, 5, |r| r
        .pids()
        .0
        .is_some_and(|p| p != video)));
    assert_eq!(
        recorder.pids().1,
        audio,
        "system audio does not follow the game's pid"
    );
    assert_eq!(
        recorder.buffer_dir().unwrap(),
        dir,
        "the buffer must be kept"
    );
    recorder.stop();
    pids.assert_all_gone();
}

#[test]
#[ignore = "runs the bundled ffmpeg for about 15 s"]
fn set_clip_seconds_changes_what_housekeeping_keeps() {
    let root = tempfile::tempdir().unwrap();
    let (recorder, _) = recorder(&root.path().join("buffer"), Arc::new(NoAudio));
    let mut pids = Pids::default();
    recorder
        .start(game("Hades"), target(), &settings(1, root.path(), false))
        .unwrap();
    let count = |r: &Recorder| {
        std::fs::read_dir(r.buffer_dir().unwrap())
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().ends_with(".ts"))
            .count()
    };
    recorder.set_clip_seconds(30);
    record_for(&recorder, &mut pids, 10.0);
    let kept = count(&recorder);
    println!("{kept} segment files with clip_seconds 30 after 10 s");
    assert!(kept >= 8, "raising the clip length must keep more: {kept}");
    recorder.set_clip_seconds(1);
    assert!(
        wait_for(&recorder, &mut pids, 3, |r| count(r) <= 7),
        "{} files",
        count(&recorder)
    );
    recorder.stop();
    pids.assert_all_gone();
}

#[test]
#[ignore = "runs the bundled ffmpeg for about 5 s"]
fn update_audio_without_running_audio_starts_it_and_keeps_the_buffer() {
    let root = tempfile::tempdir().unwrap();
    let flaky = Arc::new(FlakyAudio {
        fails: Mutex::new(1),
    });
    let (recorder, _) = recorder(&root.path().join("buffer"), flaky);
    let mut pids = Pids::default();
    let s = settings(30, &root.path().join("clips"), false);
    recorder.start(game("Hades"), target(), &s).unwrap();
    record_for(&recorder, &mut pids, 1.5);
    assert!(matches!(
        recorder.status(),
        RecorderStatus::Buffering { audio: false, .. }
    ));
    let (dir, video) = (recorder.buffer_dir().unwrap(), recorder.pids().0);
    recorder.update_audio(s.audio.clone());
    assert!(wait_for(&recorder, &mut pids, 3, |r| matches!(
        r.status(),
        RecorderStatus::Buffering { audio: true, .. }
    )));
    assert_eq!(
        recorder.buffer_dir().unwrap(),
        dir,
        "same layout: the buffer must be kept"
    );
    assert_eq!(recorder.pids().0, video, "video must not restart");
    record_for(&recorder, &mut pids, 2.0);
    recorder.stop();
    pids.assert_all_gone();
}

#[test]
#[ignore = "runs the bundled ffmpeg for about 3 s"]
fn mismatched_capture_labels_record_video_only() {
    let root = tempfile::tempdir().unwrap();
    let (recorder, _) = recorder(&root.path().join("buffer"), Arc::new(MislabeledAudio));
    let mut pids = Pids::default();
    recorder
        .start(game("Hades"), target(), &settings(5, root.path(), false))
        .unwrap();
    record_for(&recorder, &mut pids, 1.5);
    assert!(matches!(
        recorder.status(),
        RecorderStatus::Buffering { audio: false, .. }
    ));
    assert_eq!(recorder.pids().1, None);
    recorder.stop();
    pids.assert_all_gone();
}

/// Tones whose first `fails` captures fail 300 ms after starting, like a capture whose
/// client disconnects; later ones run normally.
struct DyingAudio {
    fails: Mutex<u32>,
}

struct DyingHandle {
    inner: Box<dyn AudioHandle>,
    dies_at: Option<Instant>,
}

impl AudioHandle for DyingHandle {
    fn update(&self, settings: AudioSettings) -> bool {
        self.inner.update(settings)
    }
    fn failure(&self) -> Option<String> {
        match self.dies_at {
            Some(at) if Instant::now() >= at => Some("test capture died".into()),
            _ => self.inner.failure(),
        }
    }
    fn labels(&self) -> Vec<String> {
        self.inner.labels()
    }
}

impl AudioBackend for DyingAudio {
    fn start(
        &self,
        mode: AudioMode,
        pid: u32,
        settings: AudioSettings,
        pipe: &str,
        on_report: Box<dyn Fn(SourceReport) + Send>,
    ) -> Result<Box<dyn AudioHandle>> {
        let dies = {
            let mut fails = lock(&self.fails);
            let dies = *fails > 0;
            *fails = fails.saturating_sub(1);
            dies
        };
        let inner = ToneAudio.start(mode, pid, settings, pipe, on_report)?;
        Ok(Box::new(DyingHandle {
            inner,
            dies_at: dies.then(|| Instant::now() + Duration::from_millis(300)),
        }))
    }
}

fn audio_gave_up(recorder: &Recorder) -> bool {
    let state = lock(&recorder.inner.state);
    state
        .session
        .as_ref()
        .is_some_and(|s| lock(&s.view).audio_gave_up)
}

/// Records until audio has failed four times in a row and given up (about 8 s), with one
/// slot (`Game`). Returns the recorder and the epoch folder audio gave up in.
fn record_until_audio_gives_up(root: &Path, pids: &mut Pids) -> (Recorder, Settings, PathBuf) {
    let (recorder, _) = recorder(
        &root.join("buffer"),
        Arc::new(DyingAudio {
            fails: Mutex::new(4),
        }),
    );
    let s = settings(30, &root.join("clips"), false);
    recorder.start(game("Hades"), target(), &s).unwrap();
    assert!(
        wait_for(&recorder, pids, 15, audio_gave_up),
        "audio did not give up"
    );
    let dir = recorder.buffer_dir().unwrap();
    let audio_segments = std::fs::read_dir(&dir)
        .unwrap()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().starts_with("a_"))
        .count();
    assert!(
        audio_segments > 0,
        "the gave-up epoch must hold audio segments for this test"
    );
    (recorder, s, dir)
}

#[test]
#[ignore = "runs the bundled ffmpeg for about 13 s"]
fn after_audio_gave_up_a_new_layout_starts_in_a_new_epoch() {
    let root = tempfile::tempdir().unwrap();
    let mut pids = Pids::default();
    let (recorder, s, gave_up_in) = record_until_audio_gives_up(root.path(), &mut pids);
    let mut with_mic = s.clone();
    with_mic.audio.microphone = Some("test-microphone".into());
    recorder.update_audio(with_mic.audio.clone());
    assert!(wait_for(&recorder, &mut pids, 5, |r| r.pids().1.is_some()));
    assert_ne!(
        recorder.buffer_dir().unwrap(),
        gave_up_in,
        "mixed layouts in one epoch"
    );
    record_for(&recorder, &mut pids, 3.0);
    let saved = recorder
        .save_clip(&with_mic, &root.path().join("thumbs"))
        .unwrap();
    assert_eq!(saved.tracks.len(), 2);
    let probed = probe(&saved.path);
    assert_eq!((probed.audio, probed.titles.len()), (3, 2));
    recorder.stop();
    pids.assert_all_gone();
}

#[test]
#[ignore = "runs the bundled ffmpeg for about 13 s"]
fn after_audio_gave_up_the_same_layout_starts_in_the_current_epoch() {
    let root = tempfile::tempdir().unwrap();
    let mut pids = Pids::default();
    let (recorder, s, gave_up_in) = record_until_audio_gives_up(root.path(), &mut pids);
    let video = recorder.pids().0;
    recorder.update_audio(s.audio.clone());
    assert!(wait_for(&recorder, &mut pids, 5, |r| r.pids().1.is_some()));
    assert_eq!(
        recorder.buffer_dir().unwrap(),
        gave_up_in,
        "same layout: buffer kept"
    );
    assert_eq!(recorder.pids().0, video, "video must not restart");
    record_for(&recorder, &mut pids, 3.0);
    let saved = recorder.save_clip(&s, &root.path().join("thumbs")).unwrap();
    assert_eq!(probe(&saved.path).audio, 2);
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

fn encoder_of(status: &RecorderStatus) -> Option<VideoEncoder> {
    match status {
        RecorderStatus::Buffering { encoder, .. } => Some(encoder.clone()),
        _ => None,
    }
}

#[test]
#[ignore = "runs the bundled ffmpeg for about 20 s"]
fn a_failing_hardware_encoder_falls_back_to_cpu_for_the_rest_of_the_run() {
    let root = tempfile::tempdir().unwrap();
    let (recorder, statuses) = recorder_with_encoder(
        &root.path().join("buffer"),
        Arc::new(ToneAudio),
        (CaptureMode::Window, AudioMode::Process),
        VideoEncoder::Nvenc,
    );
    let mut pids = Pids::default();
    let s = settings(30, &root.path().join("clips"), false);
    recorder.start(game("Hades"), target(), &s).unwrap();
    assert_eq!(encoder_of(&recorder.status()), Some(VideoEncoder::Nvenc));
    // Retries after 1, 2 and 4 s, then the CPU encoder.
    assert!(
        wait_for(&recorder, &mut pids, 15, |r| {
            encoder_of(&r.status()) == Some(VideoEncoder::Cpu)
                && r.buffer_dir()
                    .is_some_and(|d| !super::folder::video_segments(&d).is_empty())
        }),
        "no CPU fallback: {:?}",
        recorder.status()
    );
    // Proven after a few seconds of CPU recording.
    record_for(&recorder, &mut pids, 4.0);
    let saved = recorder.save_clip(&s, &root.path().join("thumbs")).unwrap();
    assert!(saved.duration_ms >= 2000, "{} ms", saved.duration_ms);
    assert!(
        !lock(&statuses)
            .iter()
            .any(|st| matches!(st, RecorderStatus::Failed { .. })),
        "{:?}",
        lock(&statuses)
    );
    // The next session of this run starts with the CPU encoder at once.
    recorder.start(game("Hades"), target(), &s).unwrap();
    assert_eq!(encoder_of(&recorder.status()), Some(VideoEncoder::Cpu));
    record_for(&recorder, &mut pids, 2.0);
    assert!(is_buffering(&recorder.status()));
    recorder.stop();
    pids.assert_all_gone();
}

#[test]
#[ignore = "runs the bundled ffmpeg for about 8 s"]
fn a_rejected_quality_mode_falls_back_to_constant_bitrate_on_the_same_encoder_first() {
    let root = tempfile::tempdir().unwrap();
    let (recorder, statuses) = recorder_with_source(
        &root.path().join("buffer"),
        Arc::new(ToneAudio),
        (CaptureMode::Window, AudioMode::Process),
        VideoEncoder::Nvenc,
        RecordSource::LavfiQualityRejected,
    );
    let mut pids = Pids::default();
    let s = settings(30, &root.path().join("clips"), false);
    recorder.start(game("Skyward Test"), target(), &s).unwrap();
    // The quality run ends at once; constant bitrate follows at once, with no retry wait.
    assert!(
        wait_for(&recorder, &mut pids, 4, |r| r
            .buffer_dir()
            .is_some_and(|d| !super::folder::video_segments(&d).is_empty())),
        "no constant-bitrate recording: {:?}",
        recorder.status()
    );
    // Proven after a few seconds, still on the same encoder (never the CPU one).
    record_for(&recorder, &mut pids, 3.5);
    assert!(recorder.uses_constant_fallback());
    assert!(lock(&statuses)
        .iter()
        .all(|st| encoder_of(st).is_none_or(|e| e == VideoEncoder::Nvenc)
            && !matches!(st, RecorderStatus::Failed { .. })));
    let saved = recorder.save_clip(&s, &root.path().join("thumbs")).unwrap();
    assert!(saved.duration_ms >= 2000, "{} ms", saved.duration_ms);
    // The next session of this run starts with constant bitrate: its first video process
    // keeps running.
    recorder.start(game("Skyward Test"), target(), &s).unwrap();
    let first = recorder.pids().0;
    record_for(&recorder, &mut pids, 1.5);
    assert!(first.is_some() && recorder.pids().0 == first);
    assert_eq!(encoder_of(&recorder.status()), Some(VideoEncoder::Nvenc));
    recorder.stop();
    pids.assert_all_gone();
}

#[test]
#[ignore = "runs the bundled ffmpeg for about 4 s"]
fn a_new_recorder_starts_with_its_own_encoder_again() {
    // The fallback lives in the recorder (this app run), not on disk.
    let root = tempfile::tempdir().unwrap();
    let (recorder, _) = recorder_with_encoder(
        &root.path().join("buffer"),
        Arc::new(ToneAudio),
        (CaptureMode::Window, AudioMode::Process),
        VideoEncoder::Nvenc,
    );
    let s = settings(30, &root.path().join("clips"), false);
    recorder.start(game("Hades"), target(), &s).unwrap();
    assert_eq!(encoder_of(&recorder.status()), Some(VideoEncoder::Nvenc));
    recorder.stop();
}

/// The field report's machine in miniature: the hardware encoder encodes nothing on its
/// direct path and records on the download path. The session steps down within a few
/// seconds (no window-to-monitor or backoff cycles), keeps the hardware encoder, remembers
/// the download path once it has recorded, and the next session starts on it at once.
#[test]
#[ignore = "runs the bundled ffmpeg for about 9 s"]
fn a_path_that_encodes_nothing_steps_down_fast_and_the_working_path_is_remembered() {
    use crate::encoder::{Choice, InputPath};
    let root = tempfile::tempdir().unwrap();
    let remembered: Arc<Mutex<Vec<Choice>>> = Arc::default();
    let sink = remembered.clone();
    let statuses: Statuses = Arc::default();
    let seen = statuses.clone();
    let deps = RecorderDeps {
        ffmpeg: ffmpeg_exe(),
        buffer_root: root.path().join("buffer"),
        encoder: VideoEncoder::Amf,
        rate_control: RateControl::Quality,
        path: InputPath::Direct,
        remember: Some(RememberChoice {
            write: Arc::new(move |choice: &Choice| lock(&sink).push(choice.clone())),
            probe: Arc::new(|choice: &Choice| panic!("no probe for a hardware step: {choice:?}")),
            retired: Arc::default(),
        }),
        modes: (CaptureMode::Window, AudioMode::Process),
        quality_reprobe: None,
    };
    let recorder = Recorder::with_parts(deps, RecordSource::LavfiOnlyDownload, Arc::new(ToneAudio), move |s| {
        lock(&seen).push(s)
    });
    let mut pids = Pids::default();
    let s = settings(30, &root.path().join("clips"), false);
    let begun = Instant::now();
    recorder.start(game("Skyward Test"), target(), &s).unwrap();
    // Direct twice (1 s apart), GPU conversion twice, then download records.
    assert!(
        wait_for(&recorder, &mut pids, 8, |r| r
            .buffer_dir()
            .is_some_and(|d| !super::folder::video_segments(&d).is_empty())),
        "no recording on the download path: {:?}",
        recorder.status()
    );
    let stepped_after = begun.elapsed();
    assert!(stepped_after < Duration::from_secs(6), "stepped down after {stepped_after:?}");
    record_for(&recorder, &mut pids, 3.5);
    assert_eq!(
        *lock(&remembered),
        [Choice { encoder: VideoEncoder::Amf, path: InputPath::Download, mode: RateControl::Quality }]
    );
    // Still the hardware encoder in the header, never Failed, never the CPU encoder.
    assert!(lock(&statuses).iter().all(|st| encoder_of(st).is_none_or(|e| e == VideoEncoder::Amf)
        && !matches!(st, RecorderStatus::Failed { .. })));
    assert_eq!(recorder.encoder_choice(), (VideoEncoder::Amf, RateControl::Quality));
    // The next session of this run starts on the download path: its first process lasts.
    recorder.start(game("Skyward Test"), target(), &s).unwrap();
    let first = recorder.pids().0;
    record_for(&recorder, &mut pids, 1.5);
    assert!(first.is_some() && recorder.pids().0 == first);
    recorder.stop();
    pids.assert_all_gone();
    println!("stepped to the download path after {stepped_after:?}");
}

/// A hardware encoder whose runs record frames and then end (a driver reset while
/// recording) takes the route of 1.1.2: the ordinary retries after 1, 2 and 4 s, then the
/// CPU encoder for the rest of this app run. No path step, and nothing is remembered or
/// probed: such a failure may pass.
#[test]
#[ignore = "runs the bundled ffmpeg for about 20 s"]
fn a_failure_after_frames_falls_back_to_cpu_for_this_run_only_and_remembers_nothing() {
    use crate::encoder::{Choice, InputPath};
    let root = tempfile::tempdir().unwrap();
    let calls: Arc<Mutex<Vec<String>>> = Arc::default();
    let (writes, probes) = (calls.clone(), calls.clone());
    let statuses: Statuses = Arc::default();
    let seen = statuses.clone();
    let deps = RecorderDeps {
        ffmpeg: ffmpeg_exe(),
        buffer_root: root.path().join("buffer"),
        encoder: VideoEncoder::Nvenc,
        rate_control: RateControl::Quality,
        path: InputPath::Direct,
        remember: Some(RememberChoice {
            write: Arc::new(move |c: &Choice| lock(&writes).push(format!("write {c:?}"))),
            probe: Arc::new(move |c: &Choice| {
                lock(&probes).push(format!("probe {c:?}"));
                Err("fails".into())
            }),
            retired: Arc::default(),
        }),
        modes: (CaptureMode::Window, AudioMode::Process),
        quality_reprobe: None,
    };
    let recorder = Recorder::with_parts(deps, RecordSource::LavfiEndsAfterFrames, Arc::new(ToneAudio), move |s| {
        lock(&seen).push(s)
    });
    let mut pids = Pids::default();
    let s = settings(30, &root.path().join("clips"), false);
    let begun = Instant::now();
    recorder.start(game("Hades"), target(), &s).unwrap();
    // Four runs of about 1 s with retries after 1, 2 and 4 s: the CPU after about 11 s,
    // never a quick path step.
    assert!(
        wait_for(&recorder, &mut pids, 20, |r| encoder_of(&r.status()) == Some(VideoEncoder::Cpu)),
        "no CPU fallback: {:?}",
        recorder.status()
    );
    let fell_back_after = begun.elapsed();
    assert!(fell_back_after > Duration::from_secs(9), "the ordinary retries ran: {fell_back_after:?}");
    // The CPU records and proves itself; still nothing on disk.
    record_for(&recorder, &mut pids, 4.5);
    assert!(lock(&calls).is_empty(), "{:?}", lock(&calls));
    assert!(lock(&statuses).iter().all(|st| !matches!(st, RecorderStatus::Failed { .. })));
    assert_eq!(recorder.encoder_choice().0, VideoEncoder::Cpu);
    // The next session of this run starts with the CPU encoder at once.
    recorder.start(game("Hades"), target(), &s).unwrap();
    assert_eq!(encoder_of(&recorder.status()), Some(VideoEncoder::Cpu));
    record_for(&recorder, &mut pids, 1.0);
    recorder.stop();
    assert!(lock(&calls).is_empty(), "{:?}", lock(&calls));
    pids.assert_all_gone();
    println!("fell back to the CPU encoder after {fell_back_after:?}");
}

/// The field report (desktop capture on an AMD machine) in miniature: the capture's input
/// keeps ending cleanly (exit code 0, no encoder error), as when desktop duplication is lost
/// again and again. The session keeps its hardware encoder and keeps retrying: no CPU
/// fallback (1.3.1 switched to it after about 11 s) and no failure, and what it records
/// meanwhile can be saved.
#[test]
#[ignore = "runs the bundled ffmpeg for about 18 s"]
fn a_capture_that_keeps_ending_cleanly_keeps_the_hardware_encoder_and_never_fails() {
    let root = tempfile::tempdir().unwrap();
    let (recorder, statuses) = recorder_with_source(
        &root.path().join("buffer"),
        Arc::new(ToneAudio),
        (CaptureMode::Monitor, AudioMode::Process),
        VideoEncoder::Amf,
        RecordSource::LavfiEndsCleanly,
    );
    let mut pids = Pids::default();
    let s = settings(30, &root.path().join("clips"), false);
    recorder.start(game("Skyward Test"), target(), &s).unwrap();
    // Runs of about 1 s, retried after 1, 2, 4 and 8 s: at least four runs in 16 s.
    let mut videos: Vec<u32> = Vec::new();
    let end = Instant::now() + Duration::from_secs(16);
    while Instant::now() < end {
        pids.note(&recorder);
        if let Some(pid) = recorder.pids().0.filter(|p| !videos.contains(p)) {
            videos.push(pid);
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(videos.len() >= 4, "video runs: {videos:?}");
    assert!(
        lock(&statuses).iter().all(|st| encoder_of(st).is_none_or(|e| e == VideoEncoder::Amf)
            && !matches!(st, RecorderStatus::Failed { .. })),
        "{:?}",
        lock(&statuses)
    );
    assert_eq!(recorder.encoder_choice().0, VideoEncoder::Amf);
    assert!(is_buffering(&recorder.status()), "{:?}", recorder.status());
    // Wait for a run to have recorded, then save it.
    assert!(
        wait_for(&recorder, &mut pids, 10, |r| r
            .buffer_dir()
            .is_some_and(|d| !super::folder::video_segments(&d).is_empty())),
        "nothing recorded"
    );
    let saved = recorder.save_clip(&s, &root.path().join("thumbs")).unwrap();
    assert!(saved.duration_ms > 0, "{} ms", saved.duration_ms);
    recorder.stop();
    pids.assert_all_gone();
}

/// A capture that stops working for good after its first second (desktop duplication
/// unavailable): the session keeps its encoder and never fails, a save soon after still gets
/// what was recorded, and once video has been down for the stale age the status says the
/// capture is interrupted and a save is refused with a plain message instead of presenting
/// old footage as a new clip.
#[test]
#[ignore = "runs the bundled ffmpeg for about 14 s"]
fn a_capture_that_stays_down_is_shown_as_interrupted_and_old_footage_is_not_saved() {
    let root = tempfile::tempdir().unwrap();
    let (recorder, statuses) = recorder_with_source(
        &root.path().join("buffer"),
        Arc::new(ToneAudio),
        (CaptureMode::Monitor, AudioMode::Process),
        VideoEncoder::Amf,
        RecordSource::LavfiCaptureLost,
    );
    let mut pids = Pids::default();
    let s = settings(30, &root.path().join("clips"), false);
    let begun = Instant::now();
    recorder.start(game("Skyward Test"), target(), &s).unwrap();
    record_for(&recorder, &mut pids, 3.0);
    // Down for about 2 s: not shown yet, and the footage up to the outage saves.
    let interrupted = |st: &RecorderStatus| matches!(st, RecorderStatus::Buffering { interrupted: true, .. });
    assert!(!interrupted(&recorder.status()), "{:?}", recorder.status());
    let saved = recorder.save_clip(&s, &root.path().join("thumbs")).unwrap();
    assert!(saved.duration_ms > 0);
    assert!(
        wait_for(&recorder, &mut pids, 14, |r| interrupted(&r.status())),
        "never interrupted: {:?}",
        recorder.status()
    );
    let shown_after = begun.elapsed();
    match recorder.save_clip(&s, &root.path().join("thumbs")) {
        Err(AppError::RecordingOff(message)) => assert_eq!(message, super::save::INTERRUPTED_SAVE_MESSAGE),
        other => panic!("old footage saved while interrupted: {other:?}"),
    }
    assert!(lock(&statuses).iter().all(|st| encoder_of(st).is_none_or(|e| e == VideoEncoder::Amf)
        && !matches!(st, RecorderStatus::Failed { .. })));
    recorder.stop();
    pids.assert_all_gone();
    println!("shown as interrupted after {shown_after:?}");
}
