//! End to end without a game: the real watcher, engine and recorder (Windows Graphics
//! Capture of a window through the bundled ffmpeg, WASAPI process-loopback audio) record a
//! small animated window this test starts itself (`examples/e2e_window.rs`), save a clip
//! into a temporary folder and add it to a library, then the window is closed and the
//! recording must stop with no ffmpeg left running.
//!
//! The window program is built by `cargo test` (it builds the examples) or by
//! `cargo build --example e2e_window`. Run with:
//! `cargo test --lib e2e -- --ignored --nocapture`
//!
//! Only the test's own window is looked for: the watcher gets a catalogue holding just that
//! program (registered as a manual game), never the installed Steam or Epic games.

use std::process::{Child, Command};
use std::time::{Duration, Instant};

use super::*;
use crate::app::add_saved_clip;
use crate::detect::catalogue;
use crate::library::Library;
use crate::recorder::child::{self, ffmpeg_exe, process_alive};
use crate::recorder::command;

/// The test window: `target\debug\examples\e2e_window.exe`, next to the test binary's
/// `deps` folder.
fn window_exe() -> PathBuf {
    let test_exe = std::env::current_exe().expect("test exe path");
    let profile_dir = test_exe
        .parent()
        .and_then(Path::parent)
        .expect("target profile folder");
    let exe = profile_dir.join("examples").join("e2e_window.exe");
    assert!(
        exe.is_file(),
        "{} is missing: run `cargo build --example e2e_window` first",
        exe.display()
    );
    exe
}

/// Records every status shown, with the time it arrived.
#[derive(Default)]
struct RecordingShell {
    statuses: Mutex<Vec<(Instant, RecorderStatus)>>,
    themes: Mutex<Vec<Option<String>>>,
    stopped: Mutex<Vec<String>>,
}

impl Shell for RecordingShell {
    fn status_changed(&self, status: &RecorderStatus) {
        lock(&self.statuses).push((Instant::now(), status.clone()));
    }
    fn theme_changed(&self, theme: &Theme) {
        lock(&self.themes).push(theme.game_id.clone());
    }
    fn recording_stopped(&self, reason: &str) {
        lock(&self.stopped).push(reason.to_string());
    }
    fn recording_restarted(&self) {}
}

/// Kills the test window if the test ends early.
struct WindowProcess(Child);

impl Drop for WindowProcess {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn wait_for(what: &str, limit: Duration, mut cond: impl FnMut() -> bool) -> Duration {
    let begun = Instant::now();
    while !cond() {
        assert!(
            begun.elapsed() < limit,
            "timed out after {limit:?} waiting for: {what}"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
    begun.elapsed()
}

fn segment_count(dir: Option<PathBuf>, prefix: &str) -> usize {
    dir.and_then(|d| std::fs::read_dir(d).ok())
        .map(|entries| {
            entries
                .flatten()
                .filter(|e| {
                    let name = e.file_name().to_string_lossy().into_owned();
                    name.starts_with(prefix) && name.ends_with(".ts")
                })
                .count()
        })
        .unwrap_or(0)
}

/// `ffmpeg -i` of the clip: (stderr, duration in s).
fn probe(clip: &Path) -> (String, f64) {
    let out = child::run(
        &ffmpeg_exe(),
        &command::probe_titles_args(clip),
        None,
        Duration::from_secs(30),
    )
    .expect("probe");
    let duration = out
        .stderr
        .lines()
        .find_map(|l| l.trim().strip_prefix("Duration: "))
        .and_then(|rest| rest.split(',').next())
        .map(|hms| {
            hms.split(':').fold(0.0, |acc, p| {
                acc * 60.0 + p.trim().parse::<f64>().unwrap_or(0.0)
            })
        })
        .unwrap_or_else(|| panic!("no duration in {}", out.stderr));
    (out.stderr, duration)
}

/// Decoded video frames in the clip (`frame=` of a null decode).
fn decoded_frames(clip: &Path) -> u64 {
    let args: Vec<String> = ["-hide_banner", "-nostats", "-i"]
        .into_iter()
        .map(String::from)
        .chain([clip.display().to_string()])
        .chain(
            ["-map", "0:v:0", "-f", "null", "-", "-progress", "pipe:2"]
                .into_iter()
                .map(String::from),
        )
        .collect();
    let out = child::run(&ffmpeg_exe(), &args, None, Duration::from_secs(60)).expect("decode");
    out.stderr
        .lines()
        .rev()
        .filter_map(|l| l.trim().strip_prefix("frame="))
        .filter_map(|v| v.trim().parse::<u64>().ok())
        .next()
        .unwrap_or(0)
}

#[test]
#[ignore = "records a window of its own for ~15 s with the bundled ffmpeg, WGC and WASAPI"]
fn e2e_watcher_engine_recorder_save_and_stop_with_a_real_window() {
    let exe = window_exe();
    let root = tempfile::tempdir().unwrap();
    let clips_dir = root.path().join("clips");
    let thumbs_dir = root.path().join("thumbs");
    std::fs::create_dir_all(&clips_dir).unwrap();
    std::fs::create_dir_all(&thumbs_dir).unwrap();
    let settings = Settings {
        setup_complete: true,
        clips_dir: Some(clips_dir.clone()),
        clip_seconds: 15,
        manual_games: vec![exe.clone()],
        ..Settings::default()
    };
    let source = settings.clone();
    let shell = Arc::new(RecordingShell::default());
    let engine: Arc<Engine<Recorder>> = Engine::new(
        shell.clone(),
        Arc::new(move || source.clone()),
        // No network from a test: the theme is the default with the game's id.
        Arc::new(|g: &Game| Theme {
            game_id: Some(g.id.clone()),
            ..theme::default_theme()
        }),
    );

    let probing = Instant::now();
    init_recorder(
        &engine,
        RecorderInit {
            ffmpeg: ffmpeg_exe(),
            ffmpeg_version: "e2e".into(),
            buffer_root: root.path().join("buffer"),
            encoder_cache: root.path().join("encoder.json"),
            app_version: "e2e".into(),
        },
    );
    let recorder = engine.recorder().expect("an encoder works on this machine");
    println!("encoder probe and recorder: {:?}", probing.elapsed());

    let spawned_at = Instant::now();
    let mut window = WindowProcess(
        Command::new(&exe)
            .args(["--seconds", "120"])
            .spawn()
            .expect("start the test window"),
    );
    let window_pid = window.0.id();
    println!("test window pid {window_pid}");
    // Only the test's own window is a "game".
    engine.start_watcher(|manual: &[PathBuf]| catalogue::build(None, None, manual));

    let to_buffering = wait_for("buffering", Duration::from_secs(15), || {
        matches!(engine.status(), RecorderStatus::Buffering { .. })
    });
    let game = engine.current_game().expect("current game");
    assert!(game.id.starts_with("manual:"), "{}", game.id);
    let to_first_segment = wait_for("first video segment", Duration::from_secs(15), || {
        segment_count(recorder.buffer_dir(), "v_") > 0
    });
    let first_segment_at = spawned_at.elapsed();
    println!(
        "window started -> buffering {to_buffering:?}, -> first video segment {first_segment_at:?}"
    );

    // Record about 10 s, noting every ffmpeg the recorder runs.
    let mut pids: Vec<u32> = Vec::new();
    let record_end = Instant::now() + Duration::from_secs(10);
    while Instant::now() < record_end {
        let (video, audio) = recorder.pids();
        for pid in video.into_iter().chain(audio) {
            if !pids.contains(&pid) {
                pids.push(pid);
            }
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    let status = engine.status();
    println!("status before saving: {status:?}");
    println!(
        "segments: video {}, audio {}",
        segment_count(recorder.buffer_dir(), "v_"),
        segment_count(recorder.buffer_dir(), "a_")
    );
    assert!(
        matches!(status, RecorderStatus::Buffering { audio: true, .. }),
        "{status:?}"
    );

    let library = Library::open(&root.path().join("library.db")).unwrap();
    let saving = Instant::now();
    let (saved_game, saved) = engine.save_clip(&settings, Some(&thumbs_dir)).expect("save");
    println!("save took {:?}: {}", saving.elapsed(), saved.path.display());
    assert_eq!(saved_game.id, game.id);
    let clip = add_saved_clip(&library, &saved_game, saved.clone()).expect("add to library");
    assert_eq!(library.list_clips().unwrap().len(), 1);
    assert_eq!(library.list_clips().unwrap()[0].id, clip.id);
    assert!(
        saved.path.starts_with(&clips_dir),
        "{}",
        saved.path.display()
    );
    assert!(saved.path.is_file());

    let (info, duration) = probe(&saved.path);
    let frames = decoded_frames(&saved.path);
    println!("---- ffmpeg -i of the clip ----\n{info}\n----");
    println!(
        "clip: {duration:.2} s, {frames} video frames ({:.1} fps), {} bytes, tracks {:?}, thumbnail {:?}",
        frames as f64 / duration.max(0.001),
        saved.size_bytes,
        clip.tracks,
        saved.thumbnail
    );
    let video_streams = info
        .lines()
        .filter(|l| l.contains("Stream #") && l.contains(": Video:"))
        .count();
    let audio_streams = info
        .lines()
        .filter(|l| l.contains("Stream #") && l.contains(": Audio:"))
        .count();
    assert_eq!(video_streams, 1, "{info}");
    assert_eq!(audio_streams, 2, "mix + Game: {info}");
    assert_eq!(command::parse_track_titles(&info), ["Game"]);
    assert_eq!(
        clip.tracks
            .iter()
            .map(|t| t.label.as_str())
            .collect::<Vec<_>>(),
        ["Game"]
    );
    assert!((7.0..=14.0).contains(&duration), "duration {duration}");
    assert!(
        frames as f64 >= duration * 30.0,
        "too few frames: {frames} in {duration} s"
    );

    // Close the window: the watcher reports the stop and recording ends.
    let closed_at = Instant::now();
    let _ = window.0.kill();
    let _ = window.0.wait();
    let to_idle = wait_for(
        "idle after the window closed",
        Duration::from_secs(10),
        || engine.status() == RecorderStatus::Idle && engine.current_game().is_none(),
    );
    println!("window closed -> idle {to_idle:?}");
    wait_for("ffmpeg processes gone", Duration::from_secs(5), || {
        pids.iter().all(|&p| !process_alive(p))
    });
    assert!(!pids.is_empty());
    assert!(!process_alive(window_pid));
    let themes = lock(&shell.themes).clone();
    assert_eq!(themes.first(), Some(&Some(game.id.clone())), "{themes:?}");
    assert_eq!(
        themes.last(),
        Some(&None),
        "default theme after the stop: {themes:?}"
    );
    let shown: Vec<String> = lock(&shell.statuses)
        .iter()
        .map(|(at, s)| {
            format!(
                "{:>6.2}s {s:?}",
                at.saturating_duration_since(spawned_at).as_secs_f64()
            )
        })
        .collect();
    println!("statuses shown:\n{}", shown.join("\n"));
    println!(
        "ffmpeg pids used: {pids:?}; closed -> all gone within {:?}",
        closed_at.elapsed()
    );
    let stopped = lock(&shell.stopped).clone();
    assert!(stopped.is_empty(), "no failure expected: {stopped:?}");
    engine.shutdown();
    let _ = to_first_segment;
}

/// The first stream line of `kind` (`Video` or `Audio`) in `ffmpeg -i` output.
fn stream_line<'a>(info: &'a str, kind: &str) -> &'a str {
    info.lines()
        .find(|l| l.contains("Stream #") && l.contains(&format!(": {kind}:")))
        .unwrap_or_else(|| panic!("no {kind} stream in {info}"))
}

#[test]
#[ignore = "records the primary screen and the PC's sound for ~10 s with the bundled ffmpeg (ddagrab, WASAPI loopback); the clips go to a temporary folder"]
fn e2e_desktop_capture_records_the_screen_and_games_change_only_the_attribution() {
    let root = tempfile::tempdir().unwrap();
    let clips_dir = root.path().join("clips");
    let thumbs_dir = root.path().join("thumbs");
    std::fs::create_dir_all(&clips_dir).unwrap();
    std::fs::create_dir_all(&thumbs_dir).unwrap();
    let settings = Settings {
        setup_complete: true,
        clips_dir: Some(clips_dir.clone()),
        clip_seconds: 15,
        desktop_capture: true,
        ..Settings::default()
    };
    let source = settings.clone();
    let shell = Arc::new(RecordingShell::default());
    let engine: Arc<Engine<Recorder>> = Engine::new(
        shell.clone(),
        Arc::new(move || source.clone()),
        Arc::new(|g: &Game| Theme { game_id: Some(g.id.clone()), ..theme::default_theme() }),
    );
    let (primary, _) = desktop::choose_screen(&crate::platform::list_screens(), None).expect("a screen");
    init_recorder(
        &engine,
        RecorderInit {
            ffmpeg: ffmpeg_exe(),
            ffmpeg_version: "e2e".into(),
            buffer_root: root.path().join("buffer"),
            encoder_cache: root.path().join("encoder.json"),
            app_version: "e2e".into(),
        },
    );
    let recorder = engine.recorder().expect("an encoder works on this machine");
    wait_for("desktop buffering", Duration::from_secs(15), || {
        matches!(engine.status(), RecorderStatus::Buffering { desktop: Some(_), .. })
    });
    wait_for("first video segment", Duration::from_secs(15), || {
        segment_count(recorder.buffer_dir(), "v_") > 0
    });
    std::thread::sleep(Duration::from_secs(3));
    let video_pid = recorder.pids().0.expect("video ffmpeg");

    // A game starting: no restart, the clip is filed under it.
    let game = Game {
        id: "manual:e2e-desktop".into(),
        name: "Ember Run".into(),
        install_dir: PathBuf::new(),
        source: crate::types::GameSource::Manual,
        steam_app_id: None,
    };
    let target = CaptureTarget { pid: 1, hwnd: 0, monitor_index: 0, exe: PathBuf::new(), width: 1, height: 1 };
    engine.on_detect(DetectEvent::GameStarted { game: game.clone(), target });
    let (filed, saved) = engine.save_clip(&settings, Some(&thumbs_dir)).expect("save with a game");
    assert_eq!(filed, game);
    assert_eq!(saved.path.parent(), Some(clips_dir.join("Ember Run").as_path()));
    assert_eq!(recorder.pids().0, Some(video_pid), "a game start does not restart the recording");

    // The game stopping: still no restart, the next clip is filed under Desktop.
    engine.on_detect(DetectEvent::GameStopped);
    std::thread::sleep(Duration::from_secs(1));
    let (filed, saved) = engine.save_clip(&settings, Some(&thumbs_dir)).expect("save without a game");
    assert_eq!(filed, desktop::desktop_game());
    assert_eq!(saved.path.parent(), Some(clips_dir.join("Desktop").as_path()));
    assert_eq!(recorder.pids().0, Some(video_pid), "a game stop does not restart the recording");

    let (info, duration) = probe(&saved.path);
    let video = stream_line(&info, "Video");
    println!("desktop clip: {duration:.2} s; {video}");
    let size = format!("{}x{}", primary.monitor.width, primary.monitor.height);
    assert!(video.contains(&size), "native size {size}: {video}");
    assert_eq!(command::parse_track_titles(&info), ["System sound"]);
    assert!(duration >= 3.0, "duration {duration}");

    let pids: Vec<u32> = [recorder.pids().0, recorder.pids().1].into_iter().flatten().collect();
    engine.shutdown();
    wait_for("ffmpeg processes gone", Duration::from_secs(5), || {
        pids.iter().all(|&p| !process_alive(p))
    });
    assert!(lock(&shell.stopped).is_empty(), "{:?}", lock(&shell.stopped));
}
