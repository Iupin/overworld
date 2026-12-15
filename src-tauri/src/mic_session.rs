//! The app's one microphone test (Settings → Audio → Test microphone): starting and
//! stopping it, passing settings changes to it, and reporting its level and its end to the
//! main window (`mic-level`, `mic-test-ended`).
//!
//! It never runs unseen: the interface stops it when the Audio section or Settings is left
//! or the window is hidden, the window hooks in `app.rs` stop it when the main window is
//! hidden, minimised or closed to the tray and when the app exits, and it stops itself
//! after two minutes or when a device fails.
//!
//! The played-back sound goes to the default output device. Whenever a capture could record
//! it (the default output's loopback in `System` audio mode, or a process tree that
//! contains Overworld, such as an allowed app that started it), that capture mutes the test
//! before it opens (`audio::monitor_mute`); the meter keeps working.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard};

use tauri::{AppHandle, Emitter};

use crate::applog;
use crate::audio::mic_test::{MicTest, MicTestEnd};
use crate::error::{AppError, Result};
use crate::types::{events, AudioSettings, MicLevel, MicTestEndReason, MicTestEnded};

const MAIN_WINDOW: &str = "main";

/// The current microphone test, if any.
#[derive(Default)]
pub struct MicSession {
    inner: Mutex<Inner>,
    /// Ids handed out; the interface ignores events of a test it no longer shows.
    last_id: AtomicU64,
}

#[derive(Default)]
struct Inner {
    test: Option<MicTest>,
    /// Bumped by every stop, so a test that finishes starting after a stop was asked for
    /// is dropped instead of kept.
    stops: u64,
    /// The latest audio settings seen, and a count of changes, so a test that finishes
    /// starting after a change gets it.
    audio: Option<AudioSettings>,
    audio_changes: u64,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|p| p.into_inner())
}

/// Debug builds only: `OVERWORLD_MIC_TEST_SILENT` makes the test play silence (for runs on
/// a development machine where the microphone must not be heard from the speakers).
fn silent() -> bool {
    cfg!(debug_assertions) && std::env::var_os("OVERWORLD_MIC_TEST_SILENT").is_some()
}

impl MicSession {
    /// Stops a running test and starts a new one with `audio`; returns its id once the
    /// microphone and the output are open. Blocks for up to a few seconds while devices
    /// open: call it on a blocking thread.
    pub fn start(&self, app: &AppHandle, audio: &AudioSettings) -> Result<u64> {
        let (for_level, for_end) = (app.clone(), app.clone());
        let silent = silent();
        self.start_with(|id| {
            MicTest::start(
                id,
                audio,
                silent,
                move |report| {
                    let level = MicLevel {
                        id,
                        db: report.level.reading.db,
                        peak_db: report.level.reading.peak_db,
                        gate_open: report.level.gate_open,
                        playback: report.playback,
                    };
                    let _ = for_level.emit_to(MAIN_WINDOW, events::MIC_LEVEL, level);
                },
                move |end| {
                    let ended = ended_payload(id, end);
                    applog::info(&format!("microphone test {id} ended: {:?}", ended.reason));
                    let _ = for_end.emit_to(MAIN_WINDOW, events::MIC_TEST_ENDED, ended);
                },
            )
        })
    }

    /// [`MicSession::start`] with the test's creation passed in.
    fn start_with(&self, create: impl FnOnce(u64) -> std::result::Result<MicTest, String>) -> Result<u64> {
        self.stop();
        let (stops, changes) = {
            let inner = lock(&self.inner);
            (inner.stops, inner.audio_changes)
        };
        let id = self.last_id.fetch_add(1, Ordering::SeqCst) + 1;
        let test = create(id).map_err(AppError::MicTest)?;
        let mut inner = lock(&self.inner);
        if inner.stops != stops {
            // Stopped (window hidden, Settings left, no microphone) while the devices were
            // opening.
            drop(inner);
            drop(test);
            return Err(AppError::MicTest("The microphone test was stopped.".into()));
        }
        if inner.audio_changes != changes {
            if let Some(audio) = &inner.audio {
                test.update(audio);
            }
        }
        let old = inner.test.replace(test);
        drop(inner);
        drop(old);
        applog::info(&format!("microphone test {id} started"));
        Ok(id)
    }

    /// Takes the running test out (counting a stop) for the caller to drop outside the lock.
    fn take(&self) -> Option<MicTest> {
        let mut inner = lock(&self.inner);
        inner.stops += 1;
        inner.test.take()
    }

    /// Stops the running test, if any, waiting briefly for its thread.
    pub fn stop(&self) {
        drop(self.take());
    }

    /// Stops the running test without waiting (for the main thread's window and page
    /// events).
    pub fn stop_detached(&self) {
        if let Some(test) = self.take() {
            let stopper = std::thread::Builder::new().name("overworld-mic-test-stop".into());
            if let Err(e) = stopper.spawn(move || drop(test)) {
                applog::warn(&format!("cannot stop the microphone test in the background: {e}"));
            }
        }
    }

    /// New settings: applied live to a running test (or one still starting); no microphone
    /// stops it.
    pub fn settings_changed(&self, audio: &AudioSettings) {
        let mut inner = lock(&self.inner);
        inner.audio = Some(audio.clone());
        inner.audio_changes += 1;
        if audio.microphone.is_none() {
            inner.stops += 1;
            let test = inner.test.take();
            drop(inner);
            drop(test);
            return;
        }
        if let Some(test) = inner.test.as_ref().filter(|t| t.is_running()) {
            test.update(audio);
        }
    }

    /// A gate threshold to try in the running test while the slider is dragged; not saved.
    pub fn preview_threshold(&self, threshold_db: f32) {
        if let Some(test) = lock(&self.inner).test.as_ref() {
            test.preview_threshold(threshold_db);
        }
    }
}

fn ended_payload(id: u64, end: MicTestEnd) -> MicTestEnded {
    let (reason, message) = match end {
        MicTestEnd::Stopped => (MicTestEndReason::Stopped, None),
        MicTestEnd::TimedOut => (MicTestEndReason::Timeout, None),
        MicTestEnd::Failed(message) => (MicTestEndReason::Error, Some(message)),
    };
    MicTestEnded { id, reason, message }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::mic_test::fake_test;

    #[test]
    fn end_reasons_map_to_the_event() {
        assert_eq!(
            ended_payload(3, MicTestEnd::TimedOut),
            MicTestEnded { id: 3, reason: MicTestEndReason::Timeout, message: None }
        );
        assert_eq!(
            ended_payload(4, MicTestEnd::Failed("gone".into())),
            MicTestEnded { id: 4, reason: MicTestEndReason::Error, message: Some("gone".into()) }
        );
        assert_eq!(ended_payload(5, MicTestEnd::Stopped).reason, MicTestEndReason::Stopped);
    }

    #[test]
    fn stopping_without_a_test_does_nothing() {
        let session = MicSession::default();
        session.stop();
        session.stop_detached();
        session.settings_changed(&AudioSettings::default());
        session.preview_threshold(-30.0);
        assert!(lock(&session.inner).test.is_none());
    }

    fn mic(volume: u8) -> AudioSettings {
        AudioSettings { microphone: Some("{mic}".into()), mic_volume: volume, ..AudioSettings::default() }
    }

    #[test]
    fn a_started_test_is_kept_and_replaced_by_the_next() {
        let session = MicSession::default();
        let first = session.start_with(|id| Ok(fake_test(id, &mic(100)))).unwrap();
        let second = session.start_with(|id| Ok(fake_test(id, &mic(100)))).unwrap();
        assert_eq!((first, second), (1, 2));
        assert_eq!(lock(&session.inner).test.as_ref().map(MicTest::id), Some(2));
        session.stop();
        assert!(lock(&session.inner).test.is_none());
    }

    #[test]
    fn settings_changed_while_the_test_starts_are_applied_to_it() {
        let session = MicSession::default();
        session.start_with(|id| {
            session.settings_changed(&mic(30));
            Ok(fake_test(id, &mic(100)))
        })
        .unwrap();
        assert_eq!(lock(&session.inner).test.as_ref().map(MicTest::volume), Some(30));
        session.settings_changed(&mic(200));
        assert_eq!(lock(&session.inner).test.as_ref().map(MicTest::volume), Some(200), "a boost applies live");
        session.stop();
    }

    #[test]
    fn a_stop_while_the_test_starts_drops_it() {
        let session = MicSession::default();
        let result = session.start_with(|id| {
            session.stop_detached();
            Ok(fake_test(id, &mic(100)))
        });
        assert!(matches!(result, Err(AppError::MicTest(_))));
        assert!(lock(&session.inner).test.is_none());
        let result = session.start_with(|id| {
            session.settings_changed(&AudioSettings::default());
            Ok(fake_test(id, &mic(100)))
        });
        assert!(result.is_err(), "no microphone any more");
        assert!(lock(&session.inner).test.is_none());
    }
}
