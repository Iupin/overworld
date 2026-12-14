//! What a screenshot captures: the recorded game's window, the recorded screen in desktop
//! capture, or nothing when nothing is being recorded; and the game it is filed under.

use super::*;
use crate::desktop::desktop_game;

fn shot(source: ShotSource, game: Game) -> Option<ShotTarget> {
    Some(ShotTarget { source, game })
}

#[test]
fn nothing_is_captured_when_nothing_is_recorded() {
    // No recorder yet (encoder being chosen).
    let f = Fixture::new();
    assert_eq!(f.engine.screenshot_target(), None);
    // A recorder, but no game.
    let f = f.with_recorder();
    assert_eq!(f.engine.screenshot_target(), None);
    // A game whose recording stopped.
    f.engine.on_detect(started("steam:1", 7));
    f.engine.on_detect(DetectEvent::GameStopped);
    assert_eq!(f.engine.screenshot_target(), None);
}

#[test]
fn a_games_recording_is_captured_from_its_window_and_filed_under_it() {
    let f = recording();
    assert_eq!(
        f.engine.screenshot_target(),
        shot(ShotSource::Window { hwnd: 70, monitor_index: 0 }, game("steam:1"))
    );
    // The window follows the latest target.
    f.engine.on_detect(DetectEvent::TargetChanged { target: target(8) });
    assert_eq!(
        f.engine.screenshot_target(),
        shot(ShotSource::Window { hwnd: 80, monitor_index: 0 }, game("steam:1"))
    );
}

#[test]
fn a_game_that_failed_to_start_recording_is_not_captured() {
    let f = Fixture::new().with_recorder();
    f.engine.recorder().unwrap().fail_start.store(true, Ordering::SeqCst);
    f.engine.on_detect(started("steam:1", 7));
    assert_eq!(f.engine.screenshot_target(), None);
}

#[test]
fn desktop_capture_is_captured_from_the_recorded_screen() {
    let f = Fixture::new();
    lock(&f.settings).desktop_capture = true;
    let f = f.with_recorder();
    assert_eq!(
        f.engine.screenshot_target(),
        shot(ShotSource::Screen { output_index: 0 }, desktop_game())
    );
    // A game starting: same screen, filed under the game; stopping: Desktop again.
    f.engine.on_detect(started("steam:1", 7));
    assert_eq!(
        f.engine.screenshot_target(),
        shot(ShotSource::Screen { output_index: 0 }, game("steam:1"))
    );
    f.engine.on_detect(DetectEvent::GameStopped);
    assert_eq!(
        f.engine.screenshot_target(),
        shot(ShotSource::Screen { output_index: 0 }, desktop_game())
    );
}

#[test]
fn desktop_capture_of_the_chosen_screen_captures_that_screen() {
    let f = Fixture::new();
    {
        let mut settings = lock(&f.settings);
        settings.desktop_capture = true;
        settings.desktop_monitor = Some(r"\\.\DISPLAY2".into());
    }
    let f = f.with_recorder();
    assert_eq!(
        f.engine.screenshot_target(),
        shot(ShotSource::Screen { output_index: 1 }, desktop_game())
    );
}
