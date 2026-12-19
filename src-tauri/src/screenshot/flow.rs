//! The screenshot hotkey in the app: from the press to the file and the feedback.
//!
//! On the hotkey's path only the target is chosen and the press queued
//! ([`trigger`]); nothing there waits for a capture or the disk. Feedback mirrors a clip
//! save: the same chime, the in-game card ("Screenshot saved" / "Screenshot not saved")
//! while a game is in front, else a silent Windows notification, and in the app a
//! `screenshot-saved` / `screenshot-failed` event for its toast. With nothing being recorded
//! the press only sends `screenshot-nothing` (a quiet toast in the app; no sound).
//!
//! A saved screenshot gets its library row right after its file (a quick insert, before the
//! feedback, where a clips-folder move waits for it), and `library-changed` after the
//! feedback; its thumbnail is made after that on a thread of its own (see
//! `app::screenshot_thumbnails_in_background`), never in the way of the next press.

use std::path::{Path, PathBuf};
use std::time::Instant;

use tauri::{AppHandle, Emitter, Manager};

use crate::app;
use crate::applog;
use crate::chime;
use crate::clips_move::is_within;
use crate::engine::{ShotSource, ShotTarget};
use crate::error::{AppError, Result};
use crate::notice;
use crate::platform;
use crate::library::screenshots::{local_to_unix, png_size};
use crate::library::{Library, NewScreenshot};
use crate::types::{events, CaptureMode, Game, InGameNotice, NoticeKind, Screenshot, ScreenshotFailed, ScreenshotSaved};

use super::pixels::{encode_png, Frame};
use super::{fallback, is_screenshot_path, wgc, write_png, Worker};

/// One press of the screenshot hotkey, with everything taken at the moment of the press.
pub struct Press {
    target: ShotTarget,
    at: Instant,
    /// Local time of the press, for the file name.
    local: chrono::NaiveDateTime,
    /// The recorder captures games' windows (Windows 11), else their screen.
    window_mode: bool,
    ffmpeg: PathBuf,
}

/// The app's screenshot worker (managed state).
pub struct Shots(Worker<Press>);

/// Starts the screenshot worker for `app`.
pub fn start(app: &AppHandle) -> std::io::Result<Shots> {
    let handle = app.clone();
    Worker::start_prepared(wgc::prepare, capture, move |press, frame| finish(&handle, press, frame)).map(Shots)
}

/// The screenshot hotkey was pressed: queues a screenshot of what is being recorded, or
/// tells the app that nothing is.
pub fn trigger(app: &AppHandle) {
    let at = Instant::now();
    let Ok(state) = app::state(app) else { return };
    let target = state.engine.screenshot_target();
    let ffmpeg = state.recorder().map(|r| r.ffmpeg());
    let (Some(target), Some(ffmpeg)) = (target, ffmpeg) else {
        applog::info("screenshot hotkey pressed while nothing is being recorded");
        let _ = app.emit(events::SCREENSHOT_NOTHING, ());
        return;
    };
    let Some(shots) = app.try_state::<Shots>() else {
        applog::error("screenshot hotkey pressed, but screenshots could not be started");
        return;
    };
    let settings = state.settings();
    let press = Press {
        target,
        at,
        local: chrono::Local::now().naive_local(),
        window_mode: platform::modes_for_build(platform::windows_build(), settings.force_legacy_capture).0
            == CaptureMode::Window,
        ffmpeg,
    };
    if !shots.0.press(press) {
        // Quietly in the app only (no sound, no card): the presses before it are served.
        let _ = app.emit(events::SCREENSHOT_FAILED, ScreenshotFailed { message: SKIPPED_MESSAGE.into() });
    }
}

/// The app's toast for a press dropped because earlier screenshots are still being taken.
pub const SKIPPED_MESSAGE: &str =
    "Screenshot not saved: the screenshots before it are still being saved. Press again in a moment.";

/// What WGC captures for `source`, and whether with the pointer (desktop capture only).
fn wgc_item(source: ShotSource) -> (wgc::Item, bool) {
    match source {
        ShotSource::Window { hwnd, .. } => (wgc::Item::Window(hwnd), false),
        ShotSource::Screen { output_index } => (wgc::Item::Screen(output_index), true),
    }
}

/// The capture thread's work: WGC, else the FFmpeg fallback when WGC is not available for
/// the target.
fn capture(press: &Press) -> Result<Frame> {
    let (item, pointer) = wgc_item(press.target.source);
    let frame = match wgc::capture(item, pointer) {
        Ok(frame) => {
            applog::info(&format!(
                "screenshot captured {} ms after the press ({}x{}, Windows Graphics Capture)",
                press.at.elapsed().as_millis(),
                frame.width,
                frame.height
            ));
            frame
        }
        Err(wgc::WgcError::Failed(why)) => return Err(AppError::Io(std::io::Error::other(why))),
        Err(wgc::WgcError::Unavailable(why)) => {
            applog::warn(&format!("screenshot: Windows Graphics Capture not available ({why}); using FFmpeg"));
            let frame = fallback::capture(&press.ffmpeg, press.target.source, press.window_mode)?;
            applog::info(&format!(
                "screenshot captured {} ms after the press ({}x{}, FFmpeg)",
                press.at.elapsed().as_millis(),
                frame.width,
                frame.height
            ));
            frame
        }
    };
    Ok(frame)
}

/// The user-facing message for a screenshot that was not saved.
pub fn failure_message(error: &AppError) -> String {
    match error {
        AppError::ClipsDirUnavailable(dir) if dir.as_os_str().is_empty() => {
            "Screenshot not saved: no clips folder is set".into()
        }
        AppError::ClipsDirUnavailable(dir) => format!(
            "Screenshot not saved: the clips folder {} is not available",
            dir.display()
        ),
        AppError::Io(e) => format!("Screenshot not saved: {e}"),
        AppError::RecordingOff(message) => format!("Screenshot not saved: {message}"),
        other => format!("Screenshot not saved: {other}"),
    }
}

/// The message without the "Screenshot not saved: " prefix the card's title already says.
fn short_message(message: &str) -> String {
    message.strip_prefix("Screenshot not saved: ").unwrap_or(message).to_string()
}

/// Encodes `frame` and writes it for `game_name` at `local` into `clips_dir`, unless the
/// clips folder is being moved (the file could be left behind in the old folder).
pub fn save(
    frame: Result<Frame>,
    clips_dir: Option<&Path>,
    moving: bool,
    game_name: &str,
    local: chrono::NaiveDateTime,
) -> Result<PathBuf> {
    let frame = frame?;
    let clips_dir = clips_dir.ok_or_else(|| AppError::ClipsDirUnavailable(PathBuf::new()))?;
    if moving {
        return Err(AppError::RecordingOff(
            "the clips folder is being moved; try again when that has finished".into(),
        ));
    }
    let png = encode_png(&frame)?;
    write_png(clips_dir, game_name, local, &png)
}

/// Adds the screenshot just written at `path` to the library as `game`'s, taken at local time
/// `local`: its size and its PNG header's width and height are read, nothing more.
pub fn add_to_library(library: &Library, path: &Path, game: &Game, local: chrono::NaiveDateTime) -> Result<Screenshot> {
    let size = std::fs::metadata(path)?.len();
    let (width, height) = png_size(path).unwrap_or((0, 0));
    library.add_screenshot(NewScreenshot {
        path: path.to_path_buf(),
        game_id: game.id.clone(),
        game_name: game.name.clone(),
        created_at: local_to_unix(local).unwrap_or_else(|| chrono::Utc::now().timestamp()),
        size_bytes: i64::try_from(size).unwrap_or(i64::MAX),
        width,
        height,
    })
}

/// The writing thread's work: save (the file, then its library row), then the feedback, then
/// the library is told and the thumbnail asked for.
fn finish(app: &AppHandle, press: Press, frame: Result<Frame>) {
    let state = app::state(app);
    let sound_on = state.as_ref().map_or(true, |state| state.settings().save_sound);
    // Where the feedback goes is decided here, off the hotkey's path (it may read a cached
    // theme from disk).
    let in_game = state.as_ref().ok().and_then(|state| app::in_game_context(app, state));
    let game_name = press.target.game.name.clone();
    let result = match &state {
        // The clips folder and whether it is being moved are read where a move that starts
        // now waits for this write (see `MoveFence`).
        Ok(state) => state.screenshot_write(|moving| {
            let clips_dir = state.settings().clips_dir;
            let path = save(frame, clips_dir.as_deref(), moving, &game_name, press.local)?;
            // Inside the fence: a clips-folder move that starts now finds the row and carries
            // it along. A row that could not be added is added by the next rescan.
            let added = match add_to_library(&state.library, &path, &press.target.game, press.local) {
                Ok(_) => true,
                Err(e) => {
                    applog::warn(&format!("screenshot not added to the library now (the next rescan adds it): {e}"));
                    false
                }
            };
            Ok((path, added))
        }),
        Err(_) => save(frame, None, false, &game_name, press.local).map(|path| (path, false)),
    };
    let added = result.as_ref().is_ok_and(|(_, added)| *added);
    let result = result.map(|(path, _)| path);
    match &result {
        Ok(path) => applog::info(&format!(
            "screenshot saved {} ms after the press: {}",
            press.at.elapsed().as_millis(),
            path.display()
        )),
        Err(e) => applog::warn(&format!("screenshot not saved: {e}")),
    }
    let message = result.as_ref().err().map(failure_message);
    let wav = if result.is_ok() { chime::SAVED_WAV } else { chime::FAILED_WAV };
    let sound = crate::app::play_feedback_sound(sound_on.then_some(wav));
    let shown_in_game = in_game.is_some_and(|context| {
        let notice = InGameNotice {
            id: 0,
            kind: if result.is_ok() { NoticeKind::Saved } else { NoticeKind::Failed },
            title: if result.is_ok() { "Screenshot saved" } else { "Screenshot not saved" }.into(),
            game_name: Some(game_name.clone()),
            duration_ms: None,
            message: message.as_deref().map(short_message),
            theme: context.theme,
            show_ms: notice::SHOW_MS,
            replaces: None,
        };
        notice::show(app, notice, context.hwnd).is_some()
    });
    let outcome = match &result {
        Ok(_) => "screenshot saved".to_string(),
        Err(e) => format!("screenshot not saved ({e})"),
    };
    applog::info(&crate::app::feedback_log(&outcome, sound, shown_in_game, notice::notification_state()));
    match result {
        Ok(path) => {
            let _ = app.emit(
                events::SCREENSHOT_SAVED,
                ScreenshotSaved {
                    path,
                    game_name: game_name.clone(),
                },
            );
            if !shown_in_game {
                app::notify(app, &format!("Screenshot saved — {game_name}"));
            }
            if added {
                let _ = app.emit(events::LIBRARY_CHANGED, ());
                app::screenshot_thumbnails_in_background(app);
            }
        }
        Err(_) => {
            let message = message.unwrap_or_default();
            let _ = app.emit(events::SCREENSHOT_FAILED, ScreenshotFailed { message: message.clone() });
            if !shown_in_game {
                app::notify(app, &message);
            }
        }
    }
}

/// Checks that `path` may be shown in Explorer: a screenshot (a `.png` in a `Screenshots`
/// folder) under the clips folder `clips_dir`, or one the library has (`in_library`; also one
/// left in an earlier clips folder), that exists.
pub fn check_reveal(path: &Path, clips_dir: Option<&Path>, in_library: bool) -> Result<()> {
    let inside = in_library || clips_dir.is_some_and(|dir| is_within(path, dir));
    if !is_screenshot_path(path) || !inside {
        return Err(AppError::InvalidInput(format!("{} is not a screenshot", path.display())));
    }
    if !path.try_exists()? {
        return Err(AppError::Io(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            format!("{} no longer exists", path.display()),
        )));
    }
    Ok(())
}

/// Shows the screenshot at `path` selected in Explorer (the toast's and the library's "Show
/// in folder").
pub fn reveal(app: &AppHandle, path: &Path) -> Result<()> {
    let state = app::state(app)?;
    let clips_dir = state.settings().clips_dir;
    let in_library = state.library.screenshot_at(path)?.is_some();
    check_reveal(path, clips_dir.as_deref(), in_library)?;
    app::show_in_explorer(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::screenshot::Pixels;

    fn at() -> chrono::NaiveDateTime {
        chrono::NaiveDate::from_ymd_opt(2026, 12, 14).unwrap().and_hms_opt(20, 1, 2).unwrap()
    }

    fn frame() -> Result<Frame> {
        Ok(Frame { width: 2, height: 1, pixels: Pixels::Bgra8(vec![0, 0, 255, 255, 255, 0, 0, 255]) })
    }

    #[test]
    fn a_screenshot_is_saved_under_its_game_and_is_a_real_png() {
        let dir = tempfile::tempdir().unwrap();
        let path = save(frame(), Some(dir.path()), false, "Desktop", at()).unwrap();
        assert_eq!(path, dir.path().join("Desktop").join("Screenshots").join("Desktop 2026-12-14 20-01-02.png"));
        let picture = image::open(&path).unwrap().to_rgb8();
        assert_eq!(picture.dimensions(), (2, 1));
        assert_eq!(picture.into_raw(), [255, 0, 0, 0, 0, 255]);
    }

    #[test]
    fn failures_say_why_like_a_failed_clip_save() {
        let dir = tempfile::tempdir().unwrap();
        let no_folder = save(frame(), None, false, "Lantern Deep", at()).unwrap_err();
        assert_eq!(failure_message(&no_folder), "Screenshot not saved: no clips folder is set");
        let moving = save(frame(), Some(dir.path()), true, "Lantern Deep", at()).unwrap_err();
        assert_eq!(
            failure_message(&moving),
            "Screenshot not saved: the clips folder is being moved; try again when that has finished"
        );
        assert!(!dir.path().join("Lantern Deep").exists(), "nothing written during a move");
        let capture = save(
            Err(AppError::Io(std::io::Error::other("the game's window is minimised"))),
            Some(dir.path()),
            false,
            "Lantern Deep",
            at(),
        )
        .unwrap_err();
        assert_eq!(failure_message(&capture), "Screenshot not saved: the game's window is minimised");
        std::fs::write(dir.path().join("Lantern Deep"), b"a file, not a folder").unwrap();
        let unwritable = save(frame(), Some(dir.path()), false, "Lantern Deep", at()).unwrap_err();
        assert!(
            failure_message(&unwritable).starts_with("Screenshot not saved: the clips folder ")
                && failure_message(&unwritable).ends_with(r"Lantern Deep\Screenshots is not available"),
            "{}",
            failure_message(&unwritable)
        );
        assert_eq!(short_message("Screenshot not saved: no clips folder is set"), "no clips folder is set");
        // A press dropped while earlier screenshots are still being saved says so in the
        // same words as any other screenshot that was not saved.
        assert_eq!(
            short_message(SKIPPED_MESSAGE),
            "the screenshots before it are still being saved. Press again in a moment."
        );
    }

    #[test]
    fn a_saved_screenshot_gets_its_library_row_with_its_game_time_and_size() {
        let dir = tempfile::tempdir().unwrap();
        let path = save(frame(), Some(dir.path()), false, "Desktop", at()).unwrap();
        let library = Library::open_in_memory().unwrap();
        let game = Game {
            id: "desktop".into(),
            name: "Desktop".into(),
            install_dir: PathBuf::new(),
            source: crate::types::GameSource::Manual,
            steam_app_id: None,
        };
        let shot = add_to_library(&library, &path, &game, at()).unwrap();
        assert_eq!(shot.path, path);
        assert_eq!((shot.game_id.as_str(), shot.game_name.as_str()), ("desktop", "Desktop"));
        assert_eq!(shot.name, "Desktop 2026-12-14 20-01-02");
        assert_eq!(Some(shot.created_at), local_to_unix(at()));
        assert_eq!((shot.width, shot.height), (2, 1));
        assert_eq!(shot.size_bytes, std::fs::metadata(&path).unwrap().len() as i64);
        assert_eq!(shot.thumbnail_path, None, "made later, off the feedback's path");
        assert_eq!(library.list_screenshots().unwrap(), vec![shot]);
        assert!(library.list_clips().unwrap().is_empty());
    }

    #[test]
    fn the_pointer_is_captured_only_in_desktop_capture() {
        assert_eq!(wgc_item(ShotSource::Window { hwnd: 5, monitor_index: 0 }), (wgc::Item::Window(5), false));
        assert_eq!(wgc_item(ShotSource::Screen { output_index: 1 }), (wgc::Item::Screen(1), true));
    }

    #[test]
    fn only_screenshots_in_the_clips_folder_can_be_revealed() {
        let dir = tempfile::tempdir().unwrap();
        let path = save(frame(), Some(dir.path()), false, "Lantern Deep", at()).unwrap();
        assert!(check_reveal(&path, Some(dir.path()), false).is_ok());
        let elsewhere = tempfile::tempdir().unwrap();
        assert!(matches!(check_reveal(&path, Some(elsewhere.path()), false), Err(AppError::InvalidInput(_))));
        assert!(matches!(check_reveal(&path, None, false), Err(AppError::InvalidInput(_))));
        // A library screenshot left in an earlier clips folder can be shown wherever it is.
        assert!(check_reveal(&path, Some(elsewhere.path()), true).is_ok());
        assert!(check_reveal(&path, None, true).is_ok());
        let not_a_shot = dir.path().join("Lantern Deep").join("clip.mp4");
        std::fs::write(&not_a_shot, b"x").unwrap();
        assert!(matches!(check_reveal(&not_a_shot, Some(dir.path()), false), Err(AppError::InvalidInput(_))));
        std::fs::remove_file(&path).unwrap();
        assert!(matches!(check_reveal(&path, Some(dir.path()), false), Err(AppError::Io(_))));
    }
}
