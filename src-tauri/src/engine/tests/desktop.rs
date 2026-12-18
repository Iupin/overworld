//! Desktop capture: a whole screen is recorded game or no game; games starting and stopping
//! change only what the recording is attributed to.

use super::*;
use crate::desktop::desktop_game;

/// A desktop-capture status: `game` is what the recording is attributed to.
fn desktop_status(game: Game, monitor_missing: bool) -> RecorderStatus {
    RecorderStatus::Buffering {
        game,
        encoder: VideoEncoder::Nvenc,
        audio: true,
        mic_live: false,
        missing_audio: vec![],
        muted_audio: vec![],
        desktop: Some(DesktopStatus { monitor_missing }),
        interrupted: false,
    }
}

/// Desktop capture on, setup complete, then the recorder installed.
fn desktop_fixture() -> Fixture {
    let f = Fixture::new();
    lock(&f.settings).desktop_capture = true;
    f.with_recorder()
}

const PRIMARY_60: &str = "start desktop output 0 2560x1440 fps 60";

fn last_shown_status(f: &Fixture) -> Option<RecorderStatus> {
    f.shell.statuses().last().cloned()
}

#[test]
fn with_desktop_capture_on_the_primary_screen_is_recorded_without_a_game() {
    let f = desktop_fixture();
    assert_eq!(f.calls(), [PRIMARY_60]);
    assert_eq!(f.engine.current_game(), None);
    assert_eq!(f.engine.status(), desktop_status(desktop_game(), false));
}

#[test]
fn a_game_starting_and_stopping_changes_only_the_attribution() {
    let f = desktop_fixture();
    f.engine.on_detect(started("steam:1", 7));
    assert_eq!(f.calls(), [PRIMARY_60], "no restart, the buffer is kept");
    assert_eq!(f.engine.status(), desktop_status(game("steam:1"), false));
    eventually("the game's theme", || f.shell.themes() == [Some("steam:1".to_string())]);
    eventually("the banner names the game", || {
        last_shown_status(&f) == Some(desktop_status(game("steam:1"), false))
    });

    f.engine.on_detect(DetectEvent::GameStopped);
    assert_eq!(f.calls(), [PRIMARY_60], "no stop, no restart");
    assert_eq!(f.engine.status(), desktop_status(desktop_game(), false));
    assert_eq!(f.shell.themes().last(), Some(&None), "the default theme");
    eventually("the banner says Desktop again", || {
        last_shown_status(&f) == Some(desktop_status(desktop_game(), false))
    });
}

#[test]
fn target_changes_and_foreground_reports_leave_a_desktop_recording_alone() {
    let f = desktop_fixture();
    f.engine.on_detect(started("steam:1", 7));
    f.engine.on_detect(DetectEvent::TargetChanged { target: target(8) });
    f.engine.on_foreground(false);
    f.engine.on_foreground(true);
    assert_eq!(f.calls(), [PRIMARY_60]);
    assert_eq!(f.engine.current_target_pid(), Some(8));
}

#[test]
fn a_save_is_filed_under_the_game_current_at_that_moment() {
    let f = desktop_fixture();
    let recorder = f.engine.recorder().unwrap();
    assert_eq!(f.engine.clip_game(recorder), Some((desktop_game(), true)));
    f.engine.on_detect(started("steam:1", 7));
    assert_eq!(f.engine.clip_game(recorder), Some((game("steam:1"), true)));
    f.engine.on_detect(started("steam:2", 8));
    assert_eq!(f.engine.clip_game(recorder), Some((game("steam:2"), true)));
    f.engine.on_detect(DetectEvent::GameStopped);
    assert_eq!(f.engine.clip_game(recorder), Some((desktop_game(), true)));

    // A game's window recording files its clips under the recorded game, as before.
    let f = recording();
    let recorder = f.engine.recorder().unwrap();
    assert_eq!(f.engine.clip_game(recorder), Some((game("steam:1"), false)));
}

#[test]
fn the_chosen_screen_is_recorded() {
    let f = Fixture::new();
    {
        let mut settings = lock(&f.settings);
        settings.desktop_capture = true;
        settings.desktop_monitor = Some(r"\\.\DISPLAY2".into());
    }
    let f = f.with_recorder();
    assert_eq!(f.calls(), ["start desktop output 1 1920x1080 fps 60"]);
}

#[test]
fn a_missing_screen_records_the_primary_says_so_and_keeps_the_choice() {
    let f = Fixture::new();
    {
        let mut settings = lock(&f.settings);
        settings.desktop_capture = true;
        settings.desktop_monitor = Some(r"\\.\DISPLAY7".into());
    }
    let f = f.with_recorder();
    assert_eq!(f.calls(), [format!("{PRIMARY_60} missing")]);
    assert_eq!(f.engine.status(), desktop_status(desktop_game(), true));
    assert_eq!(lock(&f.settings).desktop_monitor.as_deref(), Some(r"\\.\DISPLAY7"));
}

#[test]
fn an_unplugged_screen_falls_back_to_the_primary_and_comes_back_when_plugged_in() {
    let f = Fixture::new();
    {
        let mut settings = lock(&f.settings);
        settings.desktop_capture = true;
        settings.desktop_monitor = Some(r"\\.\DISPLAY2".into());
    }
    let f = f.with_recorder();
    f.engine.check_desktop_screen();
    assert_eq!(f.calls().len(), 1, "nothing changed, nothing restarts");

    lock(&f.screens).truncate(1);
    f.engine.check_desktop_screen();
    assert_eq!(f.calls()[1..], [format!("{PRIMARY_60} missing")]);
    assert_eq!(f.shell.restarts(), 1);
    f.engine.check_desktop_screen();
    assert_eq!(f.calls().len(), 2);

    *lock(&f.screens) = two_screens();
    f.engine.check_desktop_screen();
    assert_eq!(f.calls()[2..], ["start desktop output 1 1920x1080 fps 60"]);
    assert_eq!(f.engine.status(), desktop_status(desktop_game(), false));
    assert_eq!(f.shell.restarts(), 2);
}

#[test]
fn the_screen_check_does_nothing_with_desktop_capture_off() {
    let f = recording();
    lock(&f.screens).clear();
    f.engine.check_desktop_screen();
    assert_eq!(f.calls().len(), 1);
}

#[test]
fn turning_desktop_capture_on_restarts_a_game_recording_as_desktop_and_says_so() {
    let f = recording();
    change_settings(&f, |s| s.desktop_capture = true);
    assert_eq!(f.calls()[1..], [PRIMARY_60]);
    assert_eq!(f.shell.restarts(), 1);
    assert_eq!(f.engine.status(), desktop_status(game("steam:1"), false));
}

#[test]
fn turning_it_on_with_nothing_recording_starts_without_a_restart_notice() {
    let f = Fixture::new().with_recorder();
    change_settings(&f, |s| s.desktop_capture = true);
    assert_eq!(f.calls(), [PRIMARY_60]);
    assert_eq!(f.shell.restarts(), 0);
}

#[test]
fn turning_it_off_goes_back_to_the_game_window() {
    let f = desktop_fixture();
    f.engine.on_detect(started("steam:1", 7));
    change_settings(&f, |s| s.desktop_capture = false);
    assert_eq!(f.calls()[1..], ["start steam:1 pid 7 fps 60"]);
    assert_eq!(f.shell.restarts(), 1);
    assert_eq!(f.engine.status(), buffering("steam:1"));
    // Today's behaviour again: the game's stop stops the recording.
    f.engine.on_detect(DetectEvent::GameStopped);
    assert_eq!(f.calls()[2..], ["stop", "idle"]);
}

#[test]
fn turning_it_off_without_a_game_stops_recording() {
    let f = desktop_fixture();
    change_settings(&f, |s| s.desktop_capture = false);
    assert_eq!(f.calls()[1..], ["stop", "idle"]);
    assert_eq!(f.shell.restarts(), 0);
    assert_eq!(f.engine.status(), RecorderStatus::Idle);
}

#[test]
fn changing_the_screen_restarts_on_the_new_one() {
    let f = desktop_fixture();
    change_settings(&f, |s| s.desktop_monitor = Some(r"\\.\DISPLAY2".into()));
    assert_eq!(f.calls()[1..], ["start desktop output 1 1920x1080 fps 60"]);
    assert_eq!(f.shell.restarts(), 1);

    // With desktop capture off, choosing a screen changes nothing.
    let f = recording();
    change_settings(&f, |s| s.desktop_monitor = Some(r"\\.\DISPLAY2".into()));
    assert_eq!(f.calls().len(), 1);
}

#[test]
fn video_settings_restart_the_desktop_recording() {
    let f = desktop_fixture();
    f.engine.on_detect(started("steam:1", 7));
    change_settings(&f, |s| s.fps = 30);
    assert_eq!(f.calls()[1..], ["start desktop output 0 2560x1440 fps 30"]);
    assert_eq!(f.shell.restarts(), 1);
    assert_eq!(f.engine.status(), desktop_status(game("steam:1"), false));
}

#[test]
fn other_settings_go_to_the_running_desktop_recording() {
    let f = desktop_fixture();
    change_settings(&f, |s| {
        s.clip_seconds = 90;
        s.audio.microphone = Some("{mic}".into());
    });
    assert_eq!(f.calls()[1..], ["clip seconds 90", "audio Some(\"{mic}\") []"]);
    assert_eq!(f.shell.restarts(), 0);
}

#[test]
fn nothing_is_recorded_before_setup_and_the_desktop_starts_when_setup_completes() {
    let f = Fixture::new();
    {
        let mut settings = lock(&f.settings);
        settings.setup_complete = false;
        settings.desktop_capture = true;
    }
    let f = f.with_recorder();
    assert!(f.calls().is_empty(), "{:?}", f.calls());
    change_settings(&f, |s| s.setup_complete = true);
    assert_eq!(f.calls(), [PRIMARY_60]);
    assert_eq!(f.shell.restarts(), 0);
}

#[test]
fn desktop_capture_works_with_detection_switched_off() {
    let f = Fixture::new();
    lock(&f.settings).desktop_capture = true;
    f.engine.set_detection_off();
    let f = f.with_recorder();
    assert_eq!(f.calls(), [PRIMARY_60]);
    assert_eq!(f.engine.status(), desktop_status(desktop_game(), false));
    change_settings(&f, |s| s.desktop_capture = false);
    assert_eq!(
        f.engine.status(),
        RecorderStatus::Failed { message: DETECTION_OFF_MESSAGE.into() }
    );
}

#[test]
fn a_failed_desktop_start_is_shown_and_refuses_saves_with_the_reason() {
    let f = Fixture::new();
    lock(&f.settings).desktop_capture = true;
    let recorder = FakeRecorder::default();
    recorder.fail_start.store(true, Ordering::SeqCst);
    f.engine.set_recorder(recorder);
    let starts_with = |m: &str| m.starts_with("Recording could not start");
    assert!(
        matches!(f.engine.status(), RecorderStatus::Failed { ref message } if starts_with(message)),
        "{:?}",
        f.engine.status()
    );
    let refused = f.engine.check_can_save(&lock(&f.settings).clone());
    assert!(
        matches!(refused, Err(AppError::RecordingOff(ref m)) if m.starts_with("Recording is off: Recording could not start")),
        "{refused:?}"
    );
    // A game stopping does not hide why the desktop is not recorded.
    f.engine.on_detect(started("steam:1", 7));
    f.engine.on_detect(DetectEvent::GameStopped);
    assert!(matches!(f.engine.status(), RecorderStatus::Failed { .. }));
}

#[test]
fn a_game_start_revives_a_failed_desktop_recording() {
    let f = desktop_fixture();
    *lock(&f.engine.recorder().unwrap().status) = Some(failed("video capture keeps failing"));
    f.engine.on_detect(started("steam:1", 7));
    assert_eq!(f.calls(), [PRIMARY_60, PRIMARY_60]);
    assert_eq!(f.engine.status(), desktop_status(game("steam:1"), false));
}

#[test]
fn without_any_screen_the_reason_is_shown_and_recording_starts_once_one_appears() {
    let f = Fixture::new();
    lock(&f.settings).desktop_capture = true;
    lock(&f.screens).clear();
    let f = f.with_recorder();
    assert!(f.calls().is_empty());
    assert_eq!(
        f.engine.status(),
        RecorderStatus::Failed { message: NO_SCREEN_MESSAGE.into() }
    );
    *lock(&f.screens) = two_screens();
    f.engine.check_desktop_screen();
    assert_eq!(f.calls(), [PRIMARY_60]);
    assert_eq!(f.engine.status(), desktop_status(desktop_game(), false));
}

// ---- the update install and the FFmpeg switch ----

#[test]
fn a_desktop_recording_without_a_game_does_not_keep_an_update_or_ffmpeg_switch_waiting() {
    let f = desktop_fixture();
    assert!(!f.engine.records_a_game());
    let a_game = f.engine.records_a_game();
    assert_eq!(crate::updater::machine::busy_reason(a_game, false, false, false, false), None);
    assert_eq!(crate::ffmpeg::machine::busy_reason(a_game, false, false, false, false), None);

    // A detected game is being recorded (on the whole screen): that waits, as in game mode.
    f.engine.on_detect(started("steam:1", 7));
    assert!(f.engine.records_a_game());
    f.engine.on_detect(DetectEvent::GameStopped);
    assert!(!f.engine.records_a_game());

    // A game's window recording, also paused in the background, waits as before.
    let f = recording();
    assert!(f.engine.records_a_game());
    *lock(&f.engine.recorder().unwrap().status) = Some(RecorderStatus::Paused { game: game("steam:1") });
    assert!(f.engine.records_a_game());
    assert!(!Fixture::new().with_recorder().engine.records_a_game());
}

#[test]
fn an_ffmpeg_switch_stops_the_desktop_recording_and_its_end_starts_it_again() {
    let f = desktop_fixture();
    f.engine.hold_desktop();
    assert_eq!(f.calls(), [PRIMARY_60, "stop"]);
    assert_eq!(f.engine.status(), RecorderStatus::Idle);
    // Meanwhile nothing starts it: not the screen check, not a game, not a second hold.
    f.engine.check_desktop_screen();
    f.engine.on_detect(started("steam:1", 7));
    f.engine.hold_desktop();
    assert_eq!(f.calls(), [PRIMARY_60, "stop"]);

    // The encoders of the new FFmpeg are chosen: recording again, attributed to the game.
    f.engine.encoder_changed();
    assert_eq!(f.calls()[2..], [PRIMARY_60]);
    assert_eq!(f.engine.status(), desktop_status(game("steam:1"), false));
    f.engine.release_desktop();
    assert_eq!(f.calls().len(), 3, "a late release starts nothing more");
}

#[test]
fn a_replacement_that_failed_or_was_given_up_starts_the_desktop_again() {
    let f = desktop_fixture();
    f.engine.hold_desktop();
    f.engine.release_desktop();
    assert_eq!(f.calls(), [PRIMARY_60, "stop", PRIMARY_60]);
    assert_eq!(f.engine.status(), desktop_status(desktop_game(), false));
    f.engine.release_desktop();
    assert_eq!(f.calls().len(), 3, "released once");
}

#[test]
fn holding_for_an_ffmpeg_switch_leaves_game_mode_alone() {
    // Desktop capture off: nothing records while FFmpeg is switched, and nothing extra
    // starts afterwards.
    let f = Fixture::new().with_recorder();
    f.engine.hold_desktop();
    f.engine.release_desktop();
    assert!(f.calls().is_empty(), "{:?}", f.calls());
    // Without a recorder (the first FFmpeg) there is nothing to hold.
    let f = Fixture::new();
    lock(&f.settings).desktop_capture = true;
    f.engine.hold_desktop();
    let f = f.with_recorder();
    assert_eq!(f.calls(), [PRIMARY_60]);
}

// ---- a desktop recording that stopped working ----

fn fail_desktop(f: &Fixture) {
    *lock(&f.engine.recorder().unwrap().status) = Some(failed("video capture keeps failing"));
}

fn desktop_starts(f: &Fixture) -> usize {
    f.calls().iter().filter(|c| c.starts_with("start desktop")).count()
}

#[test]
fn a_failed_desktop_recording_is_started_again_by_the_screen_check() {
    let f = desktop_fixture();
    fail_desktop(&f);
    assert!(matches!(f.engine.status(), RecorderStatus::Failed { .. }), "the failure is shown meanwhile");
    f.engine.check_desktop_screen();
    assert_eq!(f.calls(), [PRIMARY_60, PRIMARY_60]);
    assert_eq!(f.engine.status(), desktop_status(desktop_game(), false));
    assert_eq!(f.shell.restarts(), 0, "no settings notice: nothing was changed by the user");
    f.engine.check_desktop_screen();
    assert_eq!(desktop_starts(&f), 2, "a running recording is left alone");
}

#[test]
fn a_desktop_recording_that_keeps_failing_is_restarted_further_apart() {
    let f = desktop_fixture();
    let mut started_at = Vec::new();
    for check in 0..20 {
        fail_desktop(&f);
        let before = desktop_starts(&f);
        f.engine.check_desktop_screen();
        if desktop_starts(&f) > before {
            started_at.push(check);
        }
    }
    assert_eq!(started_at, [0, 1, 2, 8], "three at once, then 30 s apart and more");
}

#[test]
fn a_desktop_start_that_failed_is_tried_again_later() {
    let f = Fixture::new();
    lock(&f.settings).desktop_capture = true;
    let recorder = FakeRecorder::default();
    recorder.fail_start.store(true, Ordering::SeqCst);
    f.engine.set_recorder(recorder);
    assert_eq!(desktop_starts(&f), 1);
    f.engine.check_desktop_screen();
    assert_eq!(desktop_starts(&f), 2);
    f.engine.recorder().unwrap().fail_start.store(false, Ordering::SeqCst);
    f.engine.check_desktop_screen();
    assert_eq!(desktop_starts(&f), 3);
    assert_eq!(f.engine.status(), desktop_status(desktop_game(), false));
}

#[test]
fn a_game_stopping_brings_a_failed_desktop_recording_back() {
    let f = desktop_fixture();
    f.engine.on_detect(started("steam:1", 7));
    fail_desktop(&f);
    f.engine.on_detect(DetectEvent::GameStopped);
    assert_eq!(f.calls(), [PRIMARY_60, PRIMARY_60]);
    assert_eq!(f.engine.status(), desktop_status(desktop_game(), false));
}

#[test]
fn nothing_is_restarted_with_desktop_capture_off() {
    let f = recording();
    *lock(&f.engine.recorder().unwrap().status) = Some(failed("window capture keeps failing"));
    f.engine.check_desktop_screen();
    assert_eq!(f.calls().len(), 1, "{:?}", f.calls());

    let f = desktop_fixture();
    fail_desktop(&f);
    change_settings(&f, |s| s.desktop_capture = false);
    let calls = f.calls().len();
    f.engine.check_desktop_screen();
    f.engine.on_detect(started("steam:1", 7));
    f.engine.on_detect(DetectEvent::GameStopped);
    assert!(!f.calls()[calls..].iter().any(|c| c.starts_with("start desktop")), "{:?}", f.calls());
}

#[test]
fn only_the_first_failure_is_reported_while_the_desktop_recording_is_brought_back() {
    let f = desktop_fixture();
    let sink = f.engine.status_sink();
    let running = desktop_status(desktop_game(), false);
    sink(failed("capture lost"));
    eventually("the first failure is reported", || f.shell.stopped() == ["capture lost"]);

    fail_desktop(&f);
    f.engine.check_desktop_screen();
    sink(running.clone());
    sink(failed("capture lost twice"));
    eventually("the status shows it", || f.shell.statuses().last() == Some(&failed("capture lost twice")));
    assert_eq!(f.shell.stopped().len(), 1, "a failure while it is brought back is not reported again");

    // Once it has recorded steadily, a new failure is reported again.
    f.engine.check_desktop_screen();
    for _ in 0..12 {
        f.engine.check_desktop_screen();
    }
    sink(running);
    sink(failed("capture lost again"));
    eventually("reported", || f.shell.stopped().len() == 2);
}

#[test]
fn shutdown_stops_the_desktop_recording_and_nothing_restarts_it() {
    let f = desktop_fixture();
    f.engine.shutdown();
    f.engine.check_desktop_screen();
    change_settings(&f, |s| s.desktop_monitor = Some(r"\\.\DISPLAY2".into()));
    assert_eq!(f.calls()[1..], ["stop"]);
}
