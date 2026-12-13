//! The app's one microphone test (Settings → Audio → Test microphone): starting and
//! stopping it, passing settings changes to it, and reporting its level and its end to the
//! main window (`mic-level`, `mic-test-ended`).
//!
//! It never runs unseen: the interface stops it when the Audio section or Settings is left
//! or the window is hidden, the window hooks in `app.rs` stop it when the main window is
//! hidden, minimised or closed to the tray and when the app exits, and it stops itself
//! after two minutes or when a device fails.
//!
//! The played-back sound goes to the default output device. A recording in `Process` audio
//! mode captures the game's process tree, which never contains Overworld, so the sound
//! cannot land in the Game track. Two cases could put it into a clip, and playback is muted
//! (the meter keeps working) while a recording runs in either: `System` audio mode (the
//! whole default output is recorded), or Overworld's own exe added as an allowed app.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard};

use tauri::{AppHandle, Emitter};

use crate::app;
use crate::applog;
use crate::audio::mic_test::{MicTest, MicTestEnd};
use crate::error::{AppError, Result};
use crate::platform;
use crate::types::{events, AudioMode, AudioSettings, MicLevel, MicTestEndReason, MicTestEnded, RecorderStatus};

const MAIN_WINDOW: &str = "main";

/// The current microphone test, if any.
#[derive(Default)]
pub struct MicSession {
    current: Mutex<Option<MicTest>>,
    /// Ids handed out; the interface ignores events of a test it no longer shows.
    last_id: AtomicU64,
    /// Bumped by every stop, so a test that finishes starting after a stop was asked for
    /// is dropped instead of kept.
    stops: AtomicU64,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|p| p.into_inner())
}

impl MicSession {
    /// Stops a running test and starts a new one with `audio`; returns its id once the
    /// microphone and the output are open. Blocks for up to a few seconds while devices
    /// open: call it on a blocking thread.
    pub fn start(&self, app: &AppHandle, audio: &AudioSettings) -> Result<u64> {
        self.stop();
        let stops = self.stops.load(Ordering::SeqCst);
        let id = self.last_id.fetch_add(1, Ordering::SeqCst) + 1;
        let build = platform::windows_build();
        let (for_playback, for_level, for_end) = (app.clone(), app.clone(), app.clone());
        let test = MicTest::start(
            id,
            audio,
            move || playback_allowed(&for_playback, build),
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
        .map_err(AppError::MicTest)?;
        if self.stops.load(Ordering::SeqCst) != stops {
            // Stopped (window hidden, Settings left) while the devices were opening.
            return Err(AppError::MicTest("The microphone test was stopped.".into()));
        }
        applog::info(&format!("microphone test {id} started"));
        if let Some(old) = lock(&self.current).replace(test) {
            drop(old);
        }
        Ok(id)
    }

    /// Stops the running test, if any, waiting briefly for its thread.
    pub fn stop(&self) {
        self.stops.fetch_add(1, Ordering::SeqCst);
        let test = lock(&self.current).take();
        drop(test);
    }

    /// Stops the running test without waiting (for the main thread's window events).
    pub fn stop_detached(&self) {
        self.stops.fetch_add(1, Ordering::SeqCst);
        if let Some(test) = lock(&self.current).take() {
            let stopper = std::thread::Builder::new().name("overworld-mic-test-stop".into());
            if let Err(e) = stopper.spawn(move || drop(test)) {
                applog::warn(&format!("cannot stop the microphone test in the background: {e}"));
            }
        }
    }

    /// New settings: applied live to a running test; no microphone stops it.
    pub fn settings_changed(&self, audio: &AudioSettings) {
        if audio.microphone.is_none() {
            self.stop();
            return;
        }
        if let Some(test) = lock(&self.current).as_ref().filter(|t| t.is_running()) {
            test.update(audio);
        }
    }
}

/// Whether the test may play its sound now: not while a recording runs that would capture
/// it (see the module documentation). `own_exe` is Overworld's exe file name.
pub fn may_play(mode: AudioMode, recording: bool, allowed_apps: &[String], own_exe: Option<&str>) -> bool {
    if !recording {
        return true;
    }
    match mode {
        AudioMode::System => false,
        AudioMode::Process => !own_exe.is_some_and(|exe| allowed_apps.iter().any(|a| a.eq_ignore_ascii_case(exe))),
    }
}

fn playback_allowed(app: &AppHandle, build: u32) -> bool {
    let Ok(state) = app::state(app) else { return false };
    let settings = state.settings();
    let (_, mode) = platform::modes_for_build(build, settings.force_legacy_capture);
    let recording = matches!(state.engine.status(), RecorderStatus::Buffering { .. } | RecorderStatus::Paused { .. });
    let own_exe = std::env::current_exe()
        .ok()
        .and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()));
    may_play(mode, recording, &settings.audio.allowed_apps, own_exe.as_deref())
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

    #[test]
    fn playback_is_muted_only_while_a_recording_could_capture_it() {
        let apps = vec!["voicechat.exe".to_string()];
        assert!(may_play(AudioMode::System, false, &apps, Some("overworld.exe")));
        assert!(!may_play(AudioMode::System, true, &apps, Some("overworld.exe")));
        assert!(may_play(AudioMode::Process, true, &apps, Some("overworld.exe")));
        let with_self = vec!["Overworld.exe".to_string()];
        assert!(!may_play(AudioMode::Process, true, &with_self, Some("overworld.exe")));
        assert!(may_play(AudioMode::Process, false, &with_self, Some("overworld.exe")));
        assert!(may_play(AudioMode::Process, true, &with_self, None));
    }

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
        assert!(lock(&session.current).is_none());
    }
}
