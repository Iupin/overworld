//! A game's recording that failed is started again by the engine's periodic recording
//! check, with the settings, encoder and FFmpeg of that moment (see `Engine::check_recording`).

use super::*;

/// The game recording's session fails (the recorder gave up after its own restarts).
fn fail_game(f: &Fixture) {
    *lock(&f.engine.recorder().unwrap().status) = Some(failed("video capture keeps failing"));
}

fn game_starts(f: &Fixture) -> Vec<String> {
    f.calls().into_iter().filter(|c| c.starts_with("start steam:")).collect()
}

#[test]
fn a_failed_game_recording_is_started_again_by_the_recording_check() {
    let f = recording();
    fail_game(&f);
    assert!(matches!(f.engine.status(), RecorderStatus::Failed { .. }), "the failure is shown meanwhile");
    f.engine.check_recording();
    assert_eq!(game_starts(&f), ["start steam:1 pid 7 fps 60"; 2]);
    assert_eq!(f.engine.status(), buffering("steam:1"), "a start that works clears the failure");
    assert_eq!(f.shell.restarts(), 0, "no settings notice: nothing was changed by the user");
    f.engine.check_recording();
    assert_eq!(game_starts(&f).len(), 2, "a running recording is left alone");
}

#[test]
fn a_game_recording_that_keeps_failing_is_started_again_further_apart() {
    let f = recording();
    let mut started_at = Vec::new();
    for check in 0..20 {
        fail_game(&f);
        let before = game_starts(&f).len();
        f.engine.check_recording();
        if game_starts(&f).len() > before {
            started_at.push(check);
        }
    }
    assert_eq!(started_at, [0, 1, 2, 8], "three at once, then 30 s apart and more");
}

#[test]
fn only_the_first_failure_of_a_game_recording_is_reported_while_it_is_brought_back() {
    let f = recording();
    let sink = f.engine.status_sink();
    sink(failed("video capture keeps failing"));
    eventually("the first failure is reported", || f.shell.stopped() == ["video capture keeps failing"]);

    fail_game(&f);
    f.engine.check_recording();
    sink(buffering("steam:1"));
    sink(failed("video capture keeps failing again"));
    eventually("the status shows it", || {
        f.shell.statuses().last() == Some(&failed("video capture keeps failing again"))
    });
    assert_eq!(f.shell.stopped().len(), 1, "a failure while it is brought back is not reported again");

    // Once it has recorded steadily (a minute of checks), a new failure is reported again.
    for _ in 0..12 {
        f.engine.check_recording();
    }
    sink(buffering("steam:1"));
    sink(failed("video capture keeps failing later"));
    eventually("reported", || f.shell.stopped().len() == 2);
}

#[test]
fn a_new_game_reports_its_failures_again() {
    let f = recording();
    fail_game(&f);
    f.engine.check_recording();
    f.engine.on_detect(DetectEvent::GameStopped);
    f.engine.on_detect(started("steam:2", 8));
    let sink = f.engine.status_sink();
    sink(buffering("steam:2"));
    sink(failed("video capture keeps failing"));
    eventually("reported", || f.shell.stopped() == ["video capture keeps failing"]);
}

#[test]
fn a_failed_start_of_a_game_recording_is_tried_again_later() {
    let f = Fixture::new().with_recorder();
    f.engine.recorder().unwrap().fail_start.store(true, Ordering::SeqCst);
    f.engine.on_detect(started("steam:1", 7));
    f.engine.check_recording();
    assert_eq!(game_starts(&f).len(), 2);
    f.engine.recorder().unwrap().fail_start.store(false, Ordering::SeqCst);
    f.engine.check_recording();
    assert_eq!(game_starts(&f).len(), 3);
    assert_eq!(f.engine.status(), buffering("steam:1"));
}

#[test]
fn a_game_recording_is_started_again_with_the_settings_of_that_moment() {
    let f = recording();
    fail_game(&f);
    // A failed recording is not restarted by the change itself (nothing records)...
    change_settings(&f, |s| s.fps = 30);
    assert_eq!(game_starts(&f).len(), 1);
    // ...but its next start uses it.
    f.engine.check_recording();
    assert_eq!(game_starts(&f)[1], "start steam:1 pid 7 fps 30");
    assert_eq!(started_with(&f).last().map(|s| s.fps), Some(30));
}

#[test]
fn a_game_recording_is_started_again_at_the_latest_target() {
    let f = recording();
    fail_game(&f);
    // A retarget after the failure starts it at once at the new target.
    f.engine.on_detect(DetectEvent::TargetChanged { target: target(9) });
    assert_eq!(game_starts(&f)[1..], ["start steam:1 pid 9 fps 60"]);
    fail_game(&f);
    f.engine.check_recording();
    assert_eq!(game_starts(&f)[2..], ["start steam:1 pid 9 fps 60"]);
}

#[test]
fn a_game_in_the_background_is_started_again_paused() {
    let f = recording();
    f.engine.on_foreground(false);
    fail_game(&f);
    f.engine.check_recording();
    assert_eq!(game_starts(&f)[1..], ["start steam:1 pid 7 fps 60 background"]);
}

#[test]
fn nothing_is_started_again_without_the_game_or_while_ffmpeg_is_replaced_or_after_shutdown() {
    // The game has gone.
    let f = recording();
    fail_game(&f);
    f.engine.on_detect(DetectEvent::GameStopped);
    f.engine.check_recording();
    assert_eq!(game_starts(&f).len(), 1, "{:?}", f.calls());

    // FFmpeg is being replaced: the switch starts it again once it is over.
    let f = recording();
    fail_game(&f);
    f.engine.hold_desktop();
    f.engine.check_recording();
    assert_eq!(game_starts(&f).len(), 1, "{:?}", f.calls());
    f.engine.encoder_changed();
    assert_eq!(game_starts(&f).len(), 2, "{:?}", f.calls());

    // Setup not complete (it starts when setup completes).
    let f = recording();
    fail_game(&f);
    lock(&f.settings).setup_complete = false;
    f.engine.check_recording();
    assert_eq!(game_starts(&f).len(), 1, "{:?}", f.calls());

    // Shut down.
    let f = recording();
    fail_game(&f);
    f.engine.shutdown();
    f.engine.check_recording();
    assert_eq!(game_starts(&f).len(), 1, "{:?}", f.calls());
}

#[test]
fn with_desktop_capture_on_the_check_brings_back_the_desktop_recording_not_the_game() {
    let f = Fixture::new();
    lock(&f.settings).desktop_capture = true;
    let f = f.with_recorder();
    f.engine.on_detect(started("steam:1", 7));
    *lock(&f.engine.recorder().unwrap().status) = Some(failed("capture lost"));
    f.engine.check_recording();
    assert!(game_starts(&f).is_empty(), "{:?}", f.calls());
    assert_eq!(f.calls().iter().filter(|c| c.starts_with("start desktop")).count(), 2, "{:?}", f.calls());
}
