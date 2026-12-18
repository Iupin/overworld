//! Engine wiring with a fake recorder, a fake shell and a scripted theme fetch.

use std::sync::mpsc::{Receiver, SyncSender};
use std::sync::atomic::AtomicU32;
use std::time::{Duration, Instant};

use super::*;
use crate::desktop::Screen;
use crate::types::{BitratePreset, GameSource, Monitor, VideoEncoder};

mod desktop;
mod game_revive;
mod screenshot;

fn game(id: &str) -> Game {
    Game {
        id: id.into(),
        name: format!("Game {id}"),
        install_dir: PathBuf::from(format!(r"C:\Games\{id}")),
        source: GameSource::Steam,
        steam_app_id: None,
    }
}

fn target(pid: u32) -> CaptureTarget {
    CaptureTarget {
        pid,
        hwnd: pid as isize * 10,
        monitor_index: 0,
        exe: PathBuf::from(r"C:\Games\x\x.exe"),
        width: 1920,
        height: 1080,
    }
}

fn started(id: &str, pid: u32) -> DetectEvent {
    DetectEvent::GameStarted {
        game: game(id),
        target: target(pid),
    }
}

fn buffering(id: &str) -> RecorderStatus {
    RecorderStatus::Buffering {
        game: game(id),
        encoder: VideoEncoder::Nvenc,
        audio: true,
        mic_live: false,
        missing_audio: vec![],
        muted_audio: vec![],
        desktop: None,
        interrupted: false,
    }
}

/// A theme recognisable by its game id.
fn theme_of(id: &str) -> Theme {
    Theme {
        game_id: Some(id.into()),
        ..theme::default_theme()
    }
}

#[derive(Debug, Clone, PartialEq)]
enum Shown {
    Status(RecorderStatus),
    Theme(Option<String>),
    /// A "Recording stopped" notice with its reason.
    Stopped(String),
    /// The "recording restarted with the new settings" notice.
    Restarted,
}

#[derive(Default)]
struct FakeShell {
    shown: Mutex<Vec<Shown>>,
    /// When set, `status_changed` waits for a message (a slow UI).
    status_gate: Mutex<Option<Receiver<()>>>,
}

impl Shell for FakeShell {
    fn status_changed(&self, status: &RecorderStatus) {
        if let Some(gate) = lock(&self.status_gate).as_ref() {
            let _ = gate.recv_timeout(Duration::from_secs(5));
        }
        lock(&self.shown).push(Shown::Status(status.clone()));
    }
    fn theme_changed(&self, theme: &Theme) {
        lock(&self.shown).push(Shown::Theme(theme.game_id.clone()));
    }
    fn recording_stopped(&self, reason: &str) {
        lock(&self.shown).push(Shown::Stopped(reason.to_string()));
    }
    fn recording_restarted(&self) {
        lock(&self.shown).push(Shown::Restarted);
    }
}

impl FakeShell {
    fn shown(&self) -> Vec<Shown> {
        lock(&self.shown).clone()
    }
    fn themes(&self) -> Vec<Option<String>> {
        self.shown()
            .into_iter()
            .filter_map(|s| match s {
                Shown::Theme(t) => Some(t),
                _ => None,
            })
            .collect()
    }
    fn stopped(&self) -> Vec<String> {
        self.shown()
            .into_iter()
            .filter_map(|s| match s {
                Shown::Stopped(reason) => Some(reason),
                _ => None,
            })
            .collect()
    }
    fn restarts(&self) -> usize {
        self.shown()
            .iter()
            .filter(|s| **s == Shown::Restarted)
            .count()
    }
    fn statuses(&self) -> Vec<RecorderStatus> {
        self.shown()
            .into_iter()
            .filter_map(|s| match s {
                Shown::Status(s) => Some(s),
                _ => None,
            })
            .collect()
    }
}

#[derive(Default)]
struct FakeRecorder {
    calls: Mutex<Vec<String>>,
    /// The settings of every start, in order.
    started_with: Mutex<Vec<Settings>>,
    status: Mutex<Option<RecorderStatus>>,
    fail_start: AtomicBool,
}

impl FakeRecorder {
    fn note(&self, call: String) {
        lock(&self.calls).push(call);
    }
}

impl Recording for FakeRecorder {
    fn start(
        &self,
        game: Game,
        target: CaptureTarget,
        settings: &Settings,
        game_is_foreground: bool,
    ) -> Result<()> {
        let background = if game_is_foreground { "" } else { " background" };
        self.note(format!(
            "start {} pid {} fps {}{background}",
            game.id, target.pid, settings.fps
        ));
        lock(&self.started_with).push(settings.clone());
        if self.fail_start.load(Ordering::SeqCst) {
            return Err(AppError::Ffmpeg("ffmpeg.exe is missing".into()));
        }
        *lock(&self.status) = Some(buffering(&game.id));
        Ok(())
    }
    fn start_desktop(
        &self,
        target: CaptureTarget,
        desktop: DesktopStatus,
        settings: &Settings,
    ) -> Result<()> {
        let missing = if desktop.monitor_missing { " missing" } else { "" };
        self.note(format!(
            "start desktop output {} {}x{} fps {}{missing}",
            target.monitor_index, target.width, target.height, settings.fps
        ));
        lock(&self.started_with).push(settings.clone());
        if self.fail_start.load(Ordering::SeqCst) {
            return Err(AppError::Ffmpeg("ffmpeg.exe is missing".into()));
        }
        *lock(&self.status) = Some(RecorderStatus::Buffering {
            game: crate::desktop::desktop_game(),
            encoder: VideoEncoder::Nvenc,
            audio: true,
            mic_live: false,
            missing_audio: vec![],
            muted_audio: vec![],
            desktop: Some(desktop),
            interrupted: false,
        });
        Ok(())
    }
    fn retarget(&self, target: CaptureTarget) -> Result<()> {
        self.note(format!(
            "retarget pid {} {}x{}",
            target.pid, target.width, target.height
        ));
        Ok(())
    }
    fn stop(&self) {
        self.note("stop".into());
        *lock(&self.status) = None;
    }
    fn idle(&self) {
        self.note("idle".into());
    }
    fn set_foreground(&self, game_is_foreground: bool) {
        self.note(format!("foreground {game_is_foreground}"));
    }
    fn set_clip_seconds(&self, seconds: u32) {
        self.note(format!("clip seconds {seconds}"));
    }
    fn update_audio(&self, audio: AudioSettings) {
        self.note(format!(
            "audio {:?} {:?}",
            audio.microphone, audio.allowed_apps
        ));
    }
    fn status(&self) -> RecorderStatus {
        lock(&self.status).clone().unwrap_or(RecorderStatus::Idle)
    }
}

/// A theme fetch that blocks each call until the test releases it (when `gated`), and
/// counts the calls running at once.
#[derive(Default)]
struct Fetches {
    calls: Mutex<Vec<String>>,
    running: Mutex<u32>,
    max_running: Mutex<u32>,
    gate: Mutex<Option<Receiver<()>>>,
}

struct Fixture {
    engine: Arc<Engine<FakeRecorder>>,
    shell: Arc<FakeShell>,
    fetches: Arc<Fetches>,
    settings: Arc<Mutex<Settings>>,
    /// The screens the engine sees (two by default, see [`two_screens`]).
    screens: Arc<Mutex<Vec<Screen>>>,
}

/// A screen with output index `output`, device name `\\.\DISPLAY<output + 1>`.
fn screen(output: u32, width: u32, height: u32, primary: bool) -> Screen {
    Screen {
        monitor: Monitor {
            id: format!(r"\\.\DISPLAY{}", output + 1),
            name: crate::desktop::display_name(output as usize),
            width,
            height,
            primary,
        },
        output_index: output,
    }
}

/// Output 0: 2560x1440, the primary; output 1: 1920x1080.
fn two_screens() -> Vec<Screen> {
    vec![screen(0, 2560, 1440, true), screen(1, 1920, 1080, false)]
}

impl Fixture {
    fn new() -> Self {
        Self::build(None)
    }

    /// Theme fetches wait for a message on the returned sender before they finish.
    fn gated() -> (Self, SyncSender<()>) {
        let (tx, rx) = mpsc::sync_channel(0);
        (Self::build(Some(rx)), tx)
    }

    fn build(gate: Option<Receiver<()>>) -> Self {
        let shell = Arc::new(FakeShell::default());
        let fetches = Arc::new(Fetches {
            gate: Mutex::new(gate),
            ..Fetches::default()
        });
        let settings = Arc::new(Mutex::new(complete_settings()));
        let source = settings.clone();
        let counter = fetches.clone();
        let fetch: ThemeFetch = Arc::new(move |g: &Game| {
            lock(&counter.calls).push(g.id.clone());
            {
                let mut running = lock(&counter.running);
                *running += 1;
                let mut max = lock(&counter.max_running);
                *max = (*max).max(*running);
            }
            if let Some(gate) = lock(&counter.gate).as_ref() {
                let _ = gate.recv_timeout(Duration::from_secs(5));
            }
            *lock(&counter.running) -= 1;
            theme_of(&g.id)
        });
        let engine = Engine::new(
            shell.clone(),
            Arc::new(move || lock(&source).clone()),
            fetch,
        );
        let screens = Arc::new(Mutex::new(two_screens()));
        let listed = screens.clone();
        engine.set_screen_source(Arc::new(move || lock(&listed).clone()));
        Fixture {
            engine,
            shell,
            fetches,
            settings,
            screens,
        }
    }

    fn with_recorder(self) -> Self {
        self.engine.set_recorder(FakeRecorder::default());
        self
    }

    fn calls(&self) -> Vec<String> {
        self.engine
            .recorder()
            .map(|r| lock(&r.calls).clone())
            .unwrap_or_default()
    }
}

/// Settings after first-run setup (recording only starts once setup is complete).
fn complete_settings() -> Settings {
    Settings {
        setup_complete: true,
        ..Settings::default()
    }
}

/// Waits up to 3 s for `cond`.
fn eventually(what: &str, cond: impl Fn() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(3);
    while !cond() {
        assert!(Instant::now() < deadline, "timed out waiting for: {what}");
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// Gives background threads a moment, for asserting that something did not happen.
fn settle() {
    std::thread::sleep(Duration::from_millis(100));
}

#[test]
fn game_start_starts_the_recorder_with_the_target_and_shows_the_game_theme() {
    let f = Fixture::new().with_recorder();
    lock(&f.settings).fps = 30;
    f.engine.on_detect(started("steam:1", 7));
    assert_eq!(f.calls(), ["start steam:1 pid 7 fps 30"]);
    assert_eq!(
        f.engine.current_game().map(|g| g.id),
        Some("steam:1".into())
    );
    eventually("theme", || {
        f.shell.themes() == [Some("steam:1".to_string())]
    });
    assert_eq!(f.engine.status(), buffering("steam:1"));
}

#[test]
fn target_change_retargets_the_recorder() {
    let f = Fixture::new().with_recorder();
    f.engine.on_detect(started("steam:1", 7));
    let mut bigger = target(8);
    bigger.width = 2560;
    bigger.height = 1440;
    f.engine
        .on_detect(DetectEvent::TargetChanged { target: bigger });
    assert_eq!(f.calls()[1], "retarget pid 8 2560x1440");
}

#[test]
fn current_target_exe_follows_the_latest_target_and_clears_on_stop() {
    let f = Fixture::new().with_recorder();
    assert_eq!(f.engine.current_target_exe(), None);
    f.engine.on_detect(started("steam:1", 7));
    let mut overlay = target(8);
    overlay.exe = PathBuf::from(r"C:\Games\x\overlay.exe");
    f.engine.on_detect(DetectEvent::TargetChanged { target: overlay });
    assert_eq!(f.engine.current_target_exe(), Some(PathBuf::from(r"C:\Games\x\overlay.exe")));
    f.engine.on_detect(DetectEvent::GameStopped);
    assert_eq!(f.engine.current_target_exe(), None);
}

#[test]
fn game_stop_stops_the_recorder_clears_the_game_and_shows_the_default_theme() {
    let f = Fixture::new().with_recorder();
    f.engine.on_detect(started("steam:1", 7));
    eventually("game theme", || !f.shell.themes().is_empty());
    f.engine.on_detect(DetectEvent::GameStopped);
    assert_eq!(f.calls(), ["start steam:1 pid 7 fps 60", "stop", "idle"]);
    assert_eq!(f.engine.current_game(), None);
    assert_eq!(f.shell.themes(), [Some("steam:1".to_string()), None]);
    assert_eq!(f.engine.status(), RecorderStatus::Idle);
}

#[test]
fn stop_or_target_change_without_a_current_game_does_nothing() {
    let f = Fixture::new().with_recorder();
    f.engine
        .on_detect(DetectEvent::TargetChanged { target: target(7) });
    f.engine.on_detect(DetectEvent::GameStopped);
    settle();
    assert!(f.calls().is_empty(), "{:?}", f.calls());
    assert!(f.shell.shown().is_empty(), "{:?}", f.shell.shown());
}

#[test]
fn a_start_while_another_game_is_current_replaces_it() {
    let f = Fixture::new().with_recorder();
    f.engine.on_detect(started("steam:1", 7));
    eventually("first theme", || f.shell.themes().len() == 1);
    // The stop between the two was lost.
    f.engine.on_detect(started("steam:2", 9));
    assert_eq!(
        f.calls(),
        ["start steam:1 pid 7 fps 60", "start steam:2 pid 9 fps 60"]
    );
    assert_eq!(
        f.engine.current_game().map(|g| g.id),
        Some("steam:2".into())
    );
    eventually("second theme", || {
        f.shell.themes().last() == Some(&Some("steam:2".into()))
    });
}

#[test]
fn a_start_replacing_another_game_shows_the_default_theme_at_once() {
    let (f, release) = Fixture::gated();
    let f = f.with_recorder();
    f.engine.on_detect(started("steam:1", 7));
    release.send(()).unwrap();
    eventually("first theme", || {
        f.shell.themes() == [Some("steam:1".to_string())]
    });
    f.engine.on_detect(started("steam:2", 9));
    // The second fetch is still waiting: the old game's theme must not linger meanwhile.
    assert_eq!(f.shell.themes(), [Some("steam:1".to_string()), None]);
    release.send(()).unwrap();
    eventually("second theme", || {
        f.shell.themes()
            == [
                Some("steam:1".to_string()),
                None,
                Some("steam:2".to_string()),
            ]
    });
}

#[test]
fn a_second_start_of_the_same_game_keeps_its_theme() {
    let f = Fixture::new().with_recorder();
    f.engine.on_detect(started("steam:1", 7));
    eventually("theme", || f.shell.themes().len() == 1);
    f.engine.on_detect(started("steam:1", 8));
    settle();
    assert!(!f.shell.themes().contains(&None), "{:?}", f.shell.themes());
}

/// A re-probe that answers from a script (`true` = an encoder works), counting its calls,
/// noting the thread it ran on, and optionally waiting for the test before answering.
struct Reprobes {
    answers: Mutex<Vec<bool>>,
    calls: Mutex<u32>,
    threads: Mutex<Vec<std::thread::ThreadId>>,
    gate: Mutex<Option<Receiver<()>>>,
}

impl Reprobes {
    fn new(answers: &[bool], gate: Option<Receiver<()>>) -> Arc<Self> {
        Arc::new(Reprobes {
            answers: Mutex::new(answers.iter().rev().copied().collect()),
            calls: Mutex::new(0),
            threads: Mutex::new(Vec::new()),
            gate: Mutex::new(gate),
        })
    }

    fn install(self: &Arc<Self>, engine: &Engine<FakeRecorder>) {
        let me = self.clone();
        engine.set_reprobe(Arc::new(move || {
            *lock(&me.calls) += 1;
            lock(&me.threads).push(std::thread::current().id());
            if let Some(gate) = lock(&me.gate).as_ref() {
                let _ = gate.recv_timeout(Duration::from_secs(5));
            }
            let works = lock(&me.answers).pop().unwrap_or(false);
            works.then(FakeRecorder::default)
        }));
    }

    fn calls(&self) -> u32 {
        *lock(&self.calls)
    }
}

fn no_encoder() -> RecorderStatus {
    RecorderStatus::Failed {
        message: NO_ENCODER_MESSAGE.into(),
    }
}

#[test]
fn the_developer_switch_shows_in_the_status() {
    let f = Fixture::new();
    assert_eq!(f.engine.status(), RecorderStatus::Idle);
    f.engine.set_detection_off();
    assert_eq!(
        f.engine.status(),
        RecorderStatus::Failed { message: DETECTION_OFF_MESSAGE.into() }
    );
    // Shown in the header, but no "Recording stopped" notification: nothing stopped.
    eventually("status shown", || !f.shell.statuses().is_empty());
    assert!(f.shell.stopped().is_empty(), "{:?}", f.shell.stopped());
}

#[test]
fn without_ffmpeg_games_are_detected_but_nothing_records_until_it_arrives() {
    let f = Fixture::new();
    let reprobes = Arc::new(AtomicU32::new(0));
    let counter = reprobes.clone();
    f.engine.set_reprobe(Arc::new(move || {
        counter.fetch_add(1, Ordering::SeqCst);
        None
    }));
    f.engine.set_ffmpeg_missing(true);
    let missing = RecorderStatus::Failed { message: FFMPEG_MISSING_MESSAGE.into() };
    assert_eq!(f.engine.status(), missing);
    // The game is seen and themed, nothing records, no encoder is probed.
    f.engine.on_detect(started("steam:1", 7));
    assert_eq!(f.engine.current_game().map(|g| g.id), Some("steam:1".into()));
    eventually("theme shown", || f.shell.themes().contains(&Some("steam:1".into())));
    assert_eq!(f.engine.status(), missing);
    settle();
    assert_eq!(reprobes.load(Ordering::SeqCst), 0, "no encoder probe without FFmpeg");
    // A save says why, clearly.
    match f.engine.check_can_save(&complete_settings()) {
        Err(AppError::RecordingOff(m)) => assert_eq!(m, FFMPEG_MISSING_SAVE_MESSAGE),
        other => panic!("{other:?}"),
    }
    // Shown in the header, but no "Recording stopped" notification: nothing stopped.
    eventually("status shown", || f.shell.statuses().contains(&missing));
    assert!(f.shell.stopped().is_empty(), "{:?}", f.shell.stopped());
    // FFmpeg arrives (no restart): the running game is recorded once the encoder is chosen.
    f.engine.set_ffmpeg_missing(false);
    assert_eq!(f.engine.status(), RecorderStatus::Idle);
    f.engine.set_recorder(FakeRecorder::default());
    assert_eq!(f.calls(), ["start steam:1 pid 7 fps 60"]);
    assert_eq!(f.engine.status(), buffering("steam:1"));
    assert!(f.engine.check_can_save(&complete_settings()).is_ok());
}

#[test]
fn without_an_encoder_the_next_game_start_probes_again_in_the_background() {
    let f = Fixture::new();
    let probes = Reprobes::new(&[false, true], None);
    probes.install(&f.engine);
    f.engine.set_no_encoder();

    f.engine.on_detect(started("steam:1", 7));
    eventually("first re-probe", || probes.calls() == 1);
    settle();
    assert!(f.engine.recorder().is_none());
    assert_eq!(f.engine.status(), no_encoder());
    f.engine.on_detect(DetectEvent::GameStopped);

    f.engine.on_detect(started("steam:2", 9));
    eventually("recording started", || {
        f.calls() == ["start steam:2 pid 9 fps 60"]
    });
    assert_eq!(probes.calls(), 2);
    assert_eq!(f.engine.status(), buffering("steam:2"));
    eventually("status shown", || {
        f.shell.statuses().last() == Some(&buffering("steam:2"))
    });
    let test_thread = std::thread::current().id();
    assert!(lock(&probes.threads).iter().all(|t| *t != test_thread));
}

#[test]
fn only_one_re_probe_runs_at_a_time() {
    let f = Fixture::new();
    let (release, gate) = mpsc::sync_channel(0);
    let probes = Reprobes::new(&[true], Some(gate));
    probes.install(&f.engine);
    f.engine.set_no_encoder();

    f.engine.on_detect(started("steam:1", 7));
    eventually("re-probe running", || probes.calls() == 1);
    f.engine.on_detect(started("steam:2", 9));
    f.engine
        .on_detect(DetectEvent::TargetChanged { target: target(10) });
    settle();
    assert_eq!(probes.calls(), 1, "a second probe must not start");
    release.send(()).unwrap();
    // The recording starts for the game current when the probe ends, at its latest target.
    eventually("recording started", || {
        f.calls() == ["start steam:2 pid 10 fps 60"]
    });
}

#[test]
fn a_re_probe_that_ends_after_the_game_stopped_starts_nothing() {
    let f = Fixture::new();
    let (release, gate) = mpsc::sync_channel(0);
    let probes = Reprobes::new(&[true], Some(gate));
    probes.install(&f.engine);
    f.engine.set_no_encoder();

    f.engine.on_detect(started("steam:1", 7));
    eventually("re-probe running", || probes.calls() == 1);
    f.engine.on_detect(DetectEvent::GameStopped);
    release.send(()).unwrap();
    eventually("recorder installed", || f.engine.recorder().is_some());
    settle();
    assert!(f.calls().is_empty(), "{:?}", f.calls());
    assert_eq!(f.engine.status(), RecorderStatus::Idle);
}

#[test]
fn a_re_probe_that_ends_after_shutdown_starts_nothing() {
    let f = Fixture::new();
    let (release, gate) = mpsc::sync_channel(0);
    let probes = Reprobes::new(&[true], Some(gate));
    probes.install(&f.engine);
    f.engine.set_no_encoder();

    f.engine.on_detect(started("steam:1", 7));
    eventually("re-probe running", || probes.calls() == 1);
    f.engine.shutdown();
    release.send(()).unwrap();
    eventually("re-probe finished", || {
        !f.engine.probing.load(Ordering::SeqCst)
    });
    settle();
    assert!(f.calls().is_empty(), "{:?}", f.calls());
}

#[test]
fn a_game_current_when_the_recorder_arrives_is_recorded_at_its_latest_target() {
    let f = Fixture::new();
    // The game is seen while the encoder is still being chosen.
    f.engine.on_detect(started("steam:1", 7));
    f.engine
        .on_detect(DetectEvent::TargetChanged { target: target(8) });
    f.engine.set_recorder(FakeRecorder::default());
    assert_eq!(f.calls(), ["start steam:1 pid 8 fps 60"]);
    assert_eq!(f.engine.status(), buffering("steam:1"));
}

#[test]
fn a_recorder_arriving_after_the_game_stopped_or_after_shutdown_starts_nothing() {
    let f = Fixture::new();
    f.engine.on_detect(started("steam:1", 7));
    f.engine.on_detect(DetectEvent::GameStopped);
    f.engine.set_recorder(FakeRecorder::default());
    assert!(f.calls().is_empty(), "{:?}", f.calls());

    let g = Fixture::new();
    g.engine.on_detect(started("steam:1", 7));
    g.engine.shutdown();
    g.engine.set_recorder(FakeRecorder::default());
    assert!(g.calls().is_empty(), "{:?}", g.calls());
}

#[test]
fn foreground_reports_go_to_the_recorder() {
    let f = Fixture::new().with_recorder();
    f.engine.on_detect(started("steam:1", 7));
    f.engine.on_foreground(false);
    f.engine.on_foreground(true);
    assert_eq!(&f.calls()[1..], ["foreground false", "foreground true"]);
}

#[test]
fn two_sightings_of_a_game_never_fetch_its_theme_twice_at_once() {
    let (f, release) = Fixture::gated();
    let f = f.with_recorder();
    f.engine.on_detect(started("steam:1", 7));
    eventually("fetch running", || lock(&f.fetches.calls).len() == 1);
    f.engine.on_detect(DetectEvent::GameStopped);
    f.engine.on_detect(started("steam:1", 8));
    settle();
    assert_eq!(
        lock(&f.fetches.calls).len(),
        1,
        "second fetch must wait or be skipped"
    );
    release.send(()).unwrap();
    eventually("theme", || {
        f.shell.themes().last() == Some(&Some("steam:1".into()))
    });
    assert_eq!(*lock(&f.fetches.max_running), 1);
}

#[test]
fn a_theme_asked_for_by_the_ui_waits_for_the_running_fetch_of_that_game() {
    let (f, release) = Fixture::gated();
    let f = f.with_recorder();
    f.engine.on_detect(started("steam:1", 7));
    eventually("fetch running", || lock(&f.fetches.calls).len() == 1);
    let engine = f.engine.clone();
    let asked = std::thread::spawn(move || engine.theme_for_game(&game("steam:1")));
    settle();
    assert_eq!(lock(&f.fetches.calls).len(), 1, "the UI's fetch must wait");
    release.send(()).unwrap();
    release.send(()).unwrap();
    let theme = asked.join().unwrap();
    assert_eq!(theme.game_id.as_deref(), Some("steam:1"));
    assert_eq!(*lock(&f.fetches.max_running), 1);
}

#[test]
fn themes_of_different_games_are_fetched_independently() {
    let f = Fixture::new();
    assert_eq!(
        f.engine.theme_for_game(&game("steam:1")).game_id.as_deref(),
        Some("steam:1")
    );
    assert_eq!(
        f.engine.theme_for_game(&game("steam:2")).game_id.as_deref(),
        Some("steam:2")
    );
}

#[test]
fn a_slow_theme_for_a_stopped_game_does_not_replace_the_default() {
    let (f, release) = Fixture::gated();
    let f = f.with_recorder();
    f.engine.on_detect(started("steam:1", 7));
    eventually("fetch running", || lock(&f.fetches.calls).len() == 1);
    f.engine.on_detect(DetectEvent::GameStopped);
    release.send(()).unwrap();
    eventually("fetch done", || *lock(&f.fetches.running) == 0);
    settle();
    assert_eq!(f.shell.themes(), [None]);
}

#[test]
fn a_slow_theme_for_a_replaced_game_is_dropped() {
    let (f, release) = Fixture::gated();
    let f = f.with_recorder();
    f.engine.on_detect(started("steam:1", 7));
    eventually("fetch running", || lock(&f.fetches.calls).len() == 1);
    f.engine.on_detect(DetectEvent::GameStopped);
    f.engine.on_detect(started("steam:2", 9));
    eventually("second fetch running", || lock(&f.fetches.calls).len() == 2);
    release.send(()).unwrap(); // whichever fetch takes it
    release.send(()).unwrap();
    eventually("fetches done", || *lock(&f.fetches.running) == 0);
    settle();
    assert_eq!(f.shell.themes(), [None, Some("steam:2".to_string())]);
}

#[test]
fn without_a_working_encoder_the_status_is_failed_and_events_are_harmless() {
    let f = Fixture::new();
    f.engine.set_no_encoder();
    let failed = RecorderStatus::Failed {
        message: "No working video encoder".into(),
    };
    assert_eq!(f.engine.status(), failed);
    eventually("status shown", || f.shell.statuses() == [failed.clone()]);
    f.engine.on_detect(started("steam:1", 7));
    f.engine.on_foreground(true);
    f.engine.on_detect(DetectEvent::GameStopped);
    assert_eq!(f.engine.status(), failed);
}

#[test]
fn a_failed_start_shows_why_until_the_game_stops() {
    let f = Fixture::new().with_recorder();
    if let Some(r) = f.engine.recorder() {
        r.fail_start.store(true, Ordering::SeqCst);
    }
    f.engine.on_detect(started("steam:1", 7));
    let status = f.engine.status();
    assert!(
        matches!(&status, RecorderStatus::Failed { message } if message.contains("ffmpeg.exe is missing")),
        "{status:?}"
    );
    eventually("failure shown", || f.shell.statuses() == [status.clone()]);
    f.engine.on_detect(DetectEvent::GameStopped);
    assert_eq!(f.engine.status(), RecorderStatus::Idle);
    eventually("idle shown", || {
        f.shell.statuses().last() == Some(&RecorderStatus::Idle)
    });
}

#[test]
fn recorder_statuses_reach_the_shell_in_order_without_blocking_the_recorder() {
    let f = Fixture::new();
    let (open, gate) = mpsc::channel();
    *lock(&f.shell.status_gate) = Some(gate);
    let sink = f.engine.status_sink();
    let begun = Instant::now();
    sink(buffering("steam:1"));
    sink(RecorderStatus::Paused {
        game: game("steam:1"),
    });
    sink(RecorderStatus::Idle);
    assert!(
        begun.elapsed() < Duration::from_millis(500),
        "the sink must not wait for the UI"
    );
    for _ in 0..3 {
        open.send(()).unwrap();
    }
    eventually("all shown", || f.shell.statuses().len() == 3);
    assert_eq!(
        f.shell.statuses(),
        [
            buffering("steam:1"),
            RecorderStatus::Paused {
                game: game("steam:1")
            },
            RecorderStatus::Idle
        ]
    );
}

#[test]
fn clip_length_applies_at_once_and_audio_goes_to_the_recorder() {
    let f = Fixture::new().with_recorder();
    let previous = Settings::default();
    let mut next = previous.clone();
    next.clip_seconds = 90;
    next.fps = 30;
    next.max_height = 720;
    next.bitrate = BitratePreset::High;
    f.engine.settings_changed(&previous, &next);
    assert_eq!(
        f.calls(),
        ["clip seconds 90"],
        "no game is recording: nothing to restart"
    );

    let mut with_mic = next.clone();
    with_mic.audio.microphone = Some("{mic}".into());
    f.engine.settings_changed(&next, &with_mic);
    assert_eq!(f.calls()[1], "audio Some(\"{mic}\") []");
    f.engine.settings_changed(&with_mic, &with_mic);
    assert_eq!(f.calls().len(), 2, "no change, no call");
}

/// The fixture recording `steam:1` (pid 7) with complete default settings.
fn recording() -> Fixture {
    let f = Fixture::new().with_recorder();
    f.engine.on_detect(started("steam:1", 7));
    assert_eq!(f.calls().len(), 1);
    f
}

/// Saves `change` applied to the current settings, as `update_settings` does: the new
/// settings are stored first, then the engine is told.
fn change_settings(f: &Fixture, change: impl FnOnce(&mut Settings)) {
    let previous = lock(&f.settings).clone();
    let mut next = previous.clone();
    change(&mut next);
    *lock(&f.settings) = next.clone();
    f.engine.settings_changed(&previous, &next);
}

fn started_with(f: &Fixture) -> Vec<Settings> {
    f.engine
        .recorder()
        .map(|r| lock(&r.started_with).clone())
        .unwrap_or_default()
}

#[test]
fn each_video_setting_restarts_a_running_recording_at_once() {
    type Change = fn(&mut Settings);
    let changes: [(&str, Change); 3] = [
        ("fps", |s| s.fps = 30),
        ("max height", |s| s.max_height = 720),
        ("bitrate", |s| s.bitrate = BitratePreset::High),
    ];
    for (what, change) in changes {
        let f = recording();
        change_settings(&f, change);
        assert_eq!(f.calls().len(), 2, "{what}: {:?}", f.calls());
        assert!(f.calls()[1].starts_with("start steam:1 pid 7"), "{what}");
        let expected = lock(&f.settings).clone();
        assert_eq!(started_with(&f)[1], expected, "{what}: restarted with the new settings");
        assert_eq!(f.shell.restarts(), 1, "{what}: the user is told");
        assert_eq!(f.engine.status(), buffering("steam:1"), "{what}");
    }
}

#[test]
fn the_restart_records_the_latest_target() {
    let f = recording();
    let mut bigger = target(8);
    bigger.width = 2560;
    f.engine
        .on_detect(DetectEvent::TargetChanged { target: bigger });
    change_settings(&f, |s| s.fps = 30);
    assert_eq!(f.calls()[2], "start steam:1 pid 8 fps 30");
}

#[test]
fn other_setting_changes_do_not_restart() {
    let f = recording();
    change_settings(&f, |s| {
        s.clip_seconds = 90;
        s.audio.microphone = Some("{mic}".into());
        s.autostart = !s.autostart;
        s.hotkey = "Ctrl+Alt+F9".into();
        s.save_sound = !s.save_sound;
        s.ingame_notification = !s.ingame_notification;
        s.ignored_exes.push("tool.exe".into());
    });
    assert_eq!(
        f.calls()[1..],
        ["clip seconds 90", "audio Some(\"{mic}\") []"]
    );
    change_settings(&f, |_| {});
    assert_eq!(f.calls().len(), 3, "no change, no call");
    assert_eq!(f.shell.restarts(), 0);
}

#[test]
fn several_changes_saved_together_restart_once() {
    let f = recording();
    change_settings(&f, |s| {
        s.fps = 30;
        s.max_height = 1080;
        s.bitrate = BitratePreset::Low;
        s.clip_seconds = 120;
        s.audio.microphone = Some("{mic}".into());
    });
    // The new session takes the clip length and the sources from the settings it starts with.
    assert_eq!(f.calls()[1..], ["start steam:1 pid 7 fps 30"]);
    assert_eq!(started_with(&f)[1], lock(&f.settings).clone());
    assert_eq!(f.shell.restarts(), 1);
}

#[test]
fn video_setting_changes_restart_nothing_without_a_recording() {
    // No game.
    let f = Fixture::new().with_recorder();
    change_settings(&f, |s| s.fps = 30);
    assert!(f.calls().is_empty(), "{:?}", f.calls());

    // A game whose start failed is not recording.
    let f = Fixture::new().with_recorder();
    f.engine.recorder().unwrap().fail_start.store(true, Ordering::SeqCst);
    f.engine.on_detect(started("steam:1", 7));
    change_settings(&f, |s| s.fps = 30);
    assert_eq!(f.calls().len(), 1, "{:?}", f.calls());

    // A game seen before setup is complete is not recorded yet; changing quality in the
    // same save that has not completed setup records nothing.
    let f = Fixture::new().with_recorder();
    lock(&f.settings).setup_complete = false;
    f.engine.on_detect(started("steam:1", 7));
    change_settings(&f, |s| s.fps = 30);
    assert!(f.calls().is_empty(), "{:?}", f.calls());

    // A recording whose session failed by itself.
    let f = recording();
    *lock(&f.engine.recorder().unwrap().status) = Some(failed("video capture keeps failing"));
    change_settings(&f, |s| s.fps = 30);
    assert_eq!(f.calls().len(), 1, "{:?}", f.calls());
    assert_eq!(f.shell.restarts(), 0);
}

#[test]
fn completing_setup_with_new_video_settings_starts_once() {
    let f = Fixture::new().with_recorder();
    lock(&f.settings).setup_complete = false;
    f.engine.on_detect(started("steam:1", 7));
    change_settings(&f, |s| {
        s.setup_complete = true;
        s.fps = 30;
    });
    assert_eq!(f.calls(), ["start steam:1 pid 7 fps 30"]);
    assert_eq!(f.shell.restarts(), 0, "a first start is no restart");
}

#[test]
fn a_failed_restart_is_reported_like_a_failed_start_and_the_settings_stay() {
    let f = recording();
    f.engine.recorder().unwrap().fail_start.store(true, Ordering::SeqCst);
    change_settings(&f, |s| s.fps = 30);
    assert_eq!(f.calls().len(), 2);
    let failed_to_start = |m: &str| m.starts_with("Recording could not start");
    assert!(
        matches!(f.engine.status(), RecorderStatus::Failed { ref message } if failed_to_start(message)),
        "{:?}",
        f.engine.status()
    );
    eventually("the failure is reported", || f.shell.stopped().len() == 1);
    assert!(failed_to_start(&f.shell.stopped()[0]), "{:?}", f.shell.stopped());
    assert_eq!(f.shell.restarts(), 0);
    assert_eq!(lock(&f.settings).fps, 30, "the new settings stay saved");
}

#[test]
fn a_restart_after_shutdown_starts_nothing() {
    let f = recording();
    f.engine.shutdown();
    change_settings(&f, |s| s.fps = 30);
    assert_eq!(f.calls().last().map(String::as_str), Some("stop"));
    assert_eq!(f.shell.restarts(), 0);
}

#[test]
fn settings_changes_before_the_recorder_exists_are_harmless() {
    let f = Fixture::new();
    let next = Settings {
        clip_seconds: 60,
        ..Settings::default()
    };
    f.engine.settings_changed(&Settings::default(), &next);
    f.engine.on_detect(started("steam:1", 7));
    eventually("theme still shown", || {
        f.shell.themes() == [Some("steam:1".to_string())]
    });
}

#[test]
fn shutdown_stops_the_recording() {
    let f = Fixture::new().with_recorder();
    f.engine.on_detect(started("steam:1", 7));
    f.engine.shutdown();
    assert_eq!(f.calls().last().map(String::as_str), Some("stop"));
}

fn failed(message: &str) -> RecorderStatus {
    RecorderStatus::Failed {
        message: message.into(),
    }
}

#[test]
fn a_failure_is_reported_once_while_it_lasts_and_again_after_a_recovery() {
    let f = Fixture::new();
    let sink = f.engine.status_sink();
    sink(buffering("steam:1"));
    sink(failed("video capture keeps failing (exit code 1)"));
    sink(failed("still failing"));
    sink(RecorderStatus::Idle);
    sink(failed("Recording could not start: ffmpeg.exe is missing"));
    eventually("all shown", || f.shell.statuses().len() == 5);
    assert_eq!(
        f.shell.stopped(),
        [
            "video capture keeps failing (exit code 1)",
            "Recording could not start: ffmpeg.exe is missing"
        ]
    );
}

#[test]
fn nothing_is_recorded_before_setup_and_recording_starts_when_setup_completes() {
    let f = Fixture::new().with_recorder();
    lock(&f.settings).setup_complete = false;
    f.engine.on_detect(started("steam:1", 7));
    assert!(f.calls().is_empty(), "{:?}", f.calls());
    let previous = lock(&f.settings).clone();
    let next = Settings {
        setup_complete: true,
        ..previous.clone()
    };
    *lock(&f.settings) = next.clone();
    f.engine.settings_changed(&previous, &next);
    assert_eq!(f.calls(), ["start steam:1 pid 7 fps 60"]);
    // Later settings changes do not start it again.
    f.engine.settings_changed(&next, &next);
    assert_eq!(f.calls().len(), 1);
}

#[test]
fn completing_setup_without_a_game_starts_nothing() {
    let f = Fixture::new().with_recorder();
    let previous = Settings::default();
    f.engine.settings_changed(&previous, &complete_settings());
    assert!(f.calls().is_empty(), "{:?}", f.calls());
}

#[test]
fn a_save_before_setup_asks_to_finish_setup_first() {
    let f = Fixture::new().with_recorder();
    let result = f.engine.check_can_save(&Settings::default());
    assert!(
        matches!(&result, Err(AppError::RecordingOff(m)) if m == "Finish setup first"),
        "{result:?}"
    );
}

#[test]
fn a_save_without_a_working_encoder_says_why_recording_is_off() {
    let f = Fixture::new();
    f.engine.set_no_encoder();
    let settings = complete_settings();
    let idle = f.engine.check_can_save(&settings);
    assert!(matches!(idle, Err(AppError::NotRecording)), "{idle:?}");
    f.engine.on_detect(started("steam:1", 7));
    let playing = f.engine.check_can_save(&settings);
    assert!(
        matches!(&playing, Err(AppError::RecordingOff(m)) if m == "Recording is off: No working video encoder"),
        "{playing:?}"
    );
}

#[test]
fn a_save_after_a_failed_start_says_why_recording_is_off() {
    let f = Fixture::new().with_recorder();
    if let Some(r) = f.engine.recorder() {
        r.fail_start.store(true, Ordering::SeqCst);
    }
    f.engine.on_detect(started("steam:1", 7));
    let result = f.engine.check_can_save(&complete_settings());
    assert!(
        matches!(&result, Err(AppError::RecordingOff(m)) if m.starts_with("Recording is off: Recording could not start") && m.contains("ffmpeg.exe is missing")),
        "{result:?}"
    );
}

#[test]
fn a_save_while_recording_normally_is_allowed() {
    let f = Fixture::new().with_recorder();
    f.engine.on_detect(started("steam:1", 7));
    assert!(f.engine.check_can_save(&complete_settings()).is_ok());
}

// ---- every start begins paused while the game is in the background (Monitor capture) ----

#[test]
fn a_settings_restart_while_the_game_is_in_the_background_starts_paused() {
    let f = recording();
    f.engine.on_foreground(false);
    change_settings(&f, |s| s.fps = 30);
    assert_eq!(f.calls().last().unwrap(), "start steam:1 pid 7 fps 30 background");
    f.engine.on_foreground(true);
    change_settings(&f, |s| s.fps = 60);
    assert_eq!(f.calls().last().unwrap(), "start steam:1 pid 7 fps 60");
}

#[test]
fn completing_setup_while_the_game_is_in_the_background_starts_paused() {
    let f = Fixture::new().with_recorder();
    lock(&f.settings).setup_complete = false;
    f.engine.on_detect(started("steam:1", 7));
    f.engine.on_foreground(false);
    change_settings(&f, |s| s.setup_complete = true);
    assert_eq!(f.calls(), ["foreground false", "start steam:1 pid 7 fps 60 background"]);
}

#[test]
fn a_recorder_arriving_while_the_game_is_in_the_background_starts_paused() {
    let f = Fixture::new();
    f.engine.on_detect(started("steam:1", 7));
    f.engine.on_foreground(false);
    f.engine.set_recorder(FakeRecorder::default());
    assert_eq!(f.calls(), ["start steam:1 pid 7 fps 60 background"]);
}

#[test]
fn a_re_probe_finishing_while_the_game_is_in_the_background_starts_paused() {
    let f = Fixture::new();
    let (release, gate) = mpsc::channel();
    let probes = Reprobes::new(&[true], Some(gate));
    probes.install(&f.engine);
    f.engine.set_no_encoder();
    f.engine.on_detect(started("steam:1", 7));
    eventually("re-probe running", || probes.calls() == 1);
    f.engine.on_foreground(false);
    release.send(()).unwrap();
    eventually("recording started", || {
        f.calls() == ["start steam:1 pid 7 fps 60 background"]
    });
}

#[test]
fn a_game_start_uses_what_is_known_about_its_foreground() {
    let f = Fixture::new().with_recorder();
    // Not known yet: started as if in front (the watcher reports it right after).
    f.engine.on_detect(started("steam:1", 7));
    assert_eq!(f.calls(), ["start steam:1 pid 7 fps 60"]);
    // The same game started again while in the background: paused.
    f.engine.on_foreground(false);
    f.engine.on_detect(started("steam:1", 7));
    assert_eq!(f.calls()[2], "start steam:1 pid 7 fps 60 background");
    // Another game, or the same after a stop: not known again.
    f.engine.on_detect(started("steam:2", 9));
    assert_eq!(f.calls()[3], "start steam:2 pid 9 fps 60");
    f.engine.on_foreground(false);
    f.engine.on_detect(DetectEvent::GameStopped);
    f.engine.on_detect(started("steam:2", 9));
    assert_eq!(f.calls().last().unwrap(), "start steam:2 pid 9 fps 60");
}

#[test]
fn a_failed_session_revived_by_a_target_change_uses_the_current_video_settings() {
    let f = recording();
    *lock(&f.engine.recorder().unwrap().status) = Some(failed("video capture keeps failing"));
    change_settings(&f, |s| s.fps = 30);
    assert_eq!(f.calls().len(), 1, "a failed session is not restarted by the change");
    f.engine
        .on_detect(DetectEvent::TargetChanged { target: target(8) });
    assert_eq!(f.calls()[1..], ["start steam:1 pid 8 fps 30"]);
}

#[test]
fn a_game_stop_lets_the_recorder_do_its_idle_work_after_the_recording_ended() {
    let f = recording();
    f.engine.on_detect(DetectEvent::GameStopped);
    assert_eq!(f.calls()[1..], ["stop", "idle"]);
}

#[test]
fn shutdown_stops_without_idle_work() {
    let f = recording();
    f.engine.shutdown();
    assert_eq!(f.calls()[1..], ["stop"]);
}

/// After the user switched FFmpeg and its encoders were chosen again, a game that is running
/// but not recorded (its start failed during the switch) is recorded; one that records is
/// left alone.
#[test]
fn after_an_ffmpeg_switch_a_running_game_that_is_not_recorded_starts_recording() {
    let f = Fixture::new().with_recorder();
    let recorder = f.engine.recorder().unwrap();
    recorder.fail_start.store(true, Ordering::SeqCst);
    f.engine.on_detect(started("steam:1", 7));
    assert!(matches!(f.engine.status(), RecorderStatus::Failed { .. }));
    recorder.fail_start.store(false, Ordering::SeqCst);
    f.engine.encoder_changed();
    assert_eq!(f.calls(), ["start steam:1 pid 7 fps 60", "start steam:1 pid 7 fps 60"]);
    assert_eq!(f.engine.status(), buffering("steam:1"));
    // Already recording: not restarted.
    f.engine.encoder_changed();
    assert_eq!(f.calls().len(), 2);
    // No game: nothing starts.
    f.engine.on_detect(DetectEvent::GameStopped);
    f.engine.encoder_changed();
    assert!(!f.calls().iter().skip(3).any(|c| c.starts_with("start")), "{:?}", f.calls());
}
