//! The wiring between detection, recording and theming, without Tauri.
//!
//! [`Engine`] reacts to the game watcher's events (start, retarget and stop the recorder;
//! fetch the game's theme), forwards recorder status changes to the [`Shell`] in order on a
//! thread of its own, and applies settings changes that affect a running recording. The
//! Tauri-specific parts (events to the UI, the tray tooltip) sit behind [`Shell`]; the
//! recorder sits behind [`Recording`], so the logic is tested with fakes and, end to end,
//! with the real recorder (see `e2e_tests`).

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};

use crate::applog;
use crate::detect::watcher::{self, WatcherHandle};
use crate::encoder::{self, RateControl};
use crate::error::{AppError, Result};
use crate::platform;
use crate::recorder::{Recorder, RecorderDeps, SavedClip};
use crate::theme;
use crate::types::{
    AudioSettings, CaptureTarget, DetectEvent, Game, RecorderStatus, Settings, Theme,
};

#[cfg(test)]
mod e2e_tests;
#[cfg(test)]
mod tests;

/// Status message when no encoder passed its probe.
pub const NO_ENCODER_MESSAGE: &str = "No working video encoder";
/// The header's status while the developer switch `OVERWORLD_NO_DETECTION` is set.
pub const DETECTION_OFF_MESSAGE: &str = "Detection off (developer switch)";
/// The header's status (and the tray tooltip's) while FFmpeg is not there.
pub const FFMPEG_MISSING_MESSAGE: &str = "FFmpeg is needed to record";
/// What a save gets while FFmpeg is not there.
pub const FFMPEG_MISSING_SAVE_MESSAGE: &str =
    "Clip not saved: FFmpeg is needed to record. Download it in Overworld's window.";

/// What the engine tells the user interface. Implementations must return quickly and must
/// not call back into the engine or the recorder.
pub trait Shell: Send + Sync + 'static {
    /// Called in order, from the engine's status thread, for every status change.
    fn status_changed(&self, status: &RecorderStatus);
    /// Called when the live theme changes (a game's theme, or the default after a stop).
    fn theme_changed(&self, theme: &Theme);
    /// Called from the status thread once when the status turns `Failed` (not again while
    /// it stays failed): tells the user that recording stopped and why.
    fn recording_stopped(&self, reason: &str);
    /// Called once after a running recording was restarted because a video setting changed
    /// (see [`Engine::settings_changed`]): tells the user that the buffer starts again.
    fn recording_restarted(&self);
}

/// The recorder operations the engine uses ([`Recorder`] in the app; fakes in tests).
pub trait Recording: Send + Sync + 'static {
    /// Starts (or restarts) recording; with `game_is_foreground` false a Monitor-capture
    /// recording starts paused.
    fn start(
        &self,
        game: Game,
        target: CaptureTarget,
        settings: &Settings,
        game_is_foreground: bool,
    ) -> Result<()>;
    fn retarget(&self, target: CaptureTarget) -> Result<()>;
    fn stop(&self);
    /// Nothing records now (after a game stop): a moment for background work that needs the
    /// encoder, which a start cancels.
    fn idle(&self);
    fn set_foreground(&self, game_is_foreground: bool);
    fn set_clip_seconds(&self, seconds: u32);
    fn update_audio(&self, audio: AudioSettings);
    fn status(&self) -> RecorderStatus;
}

impl Recording for Recorder {
    fn start(
        &self,
        game: Game,
        target: CaptureTarget,
        settings: &Settings,
        game_is_foreground: bool,
    ) -> Result<()> {
        Recorder::start_with_foreground(self, game, target, settings, game_is_foreground)
    }
    fn retarget(&self, target: CaptureTarget) -> Result<()> {
        Recorder::retarget(self, target)
    }
    fn stop(&self) {
        Recorder::stop(self);
    }
    fn idle(&self) {
        Recorder::reprobe_when_idle(self);
    }
    fn set_foreground(&self, game_is_foreground: bool) {
        Recorder::set_foreground(self, game_is_foreground);
    }
    fn set_clip_seconds(&self, seconds: u32) {
        Recorder::set_clip_seconds(self, seconds);
    }
    fn update_audio(&self, audio: AudioSettings) {
        Recorder::update_audio(self, audio);
    }
    fn status(&self) -> RecorderStatus {
        Recorder::status(self)
    }
}

/// The current settings, read whenever they are needed.
pub type SettingsSource = Arc<dyn Fn() -> Settings + Send + Sync>;
/// Builds a game's theme; may block (network). Runs on a thread of its own.
pub type ThemeFetch = Arc<dyn Fn(&Game) -> Theme + Send + Sync>;
/// Probes the encoders again and builds the recorder; `None` when still none works.
/// Blocks (up to ~40 s); the engine runs it on a thread of its own.
pub type Reprobe<R> = Arc<dyn Fn() -> Option<R> + Send + Sync>;

pub struct Engine<R: Recording> {
    shell: Arc<dyn Shell>,
    settings: SettingsSource,
    fetch_theme: ThemeFetch,
    /// Set once the encoder is known; not set while no encoder works.
    recorder: OnceLock<R>,
    no_encoder: AtomicBool,
    /// Detection and recording are switched off for this run (developer switch).
    detection_off: AtomicBool,
    /// FFmpeg is not there: games are detected, nothing is recorded, no encoder is probed.
    ffmpeg_missing: AtomicBool,
    /// Probes the encoders again after none worked (see [`Engine::set_reprobe`]).
    reprobe: Mutex<Option<Reprobe<R>>>,
    /// A re-probe is running; another is not started.
    probing: AtomicBool,
    /// Held around every decision to start or stop the recording (game start and stop on
    /// the watcher's thread, the end of a re-probe on its own), so they never interleave.
    /// Taken before `current`.
    lifecycle: Mutex<()>,
    /// Set by [`Engine::shutdown`] (under lifecycle): no recording starts after it.
    shut_down: AtomicBool,
    /// The game the watcher last reported as started. Also held while a theme is emitted,
    /// so a theme for a game that has stopped is never emitted after the default theme.
    current: Mutex<Option<Game>>,
    /// The current game's latest capture target (for a recording started by a re-probe).
    target: Mutex<Option<CaptureTarget>>,
    /// The watcher's last foreground report for the current game (`None` before the first),
    /// so every start of its recording begins paused while it is in the background (Monitor
    /// capture). Written under `lifecycle`.
    foreground: Mutex<Option<bool>>,
    /// Why the last start failed; shown as the status until the next start or stop.
    start_error: Mutex<Option<String>>,
    /// Ids of games whose theme the engine is fetching, so a second sighting does not
    /// queue another fetch.
    theme_fetches: Mutex<HashSet<String>>,
    /// One lock per game id, held around every theme fetch (the engine's and the UI's), so
    /// two fetches of one game never write its cache folder at the same time.
    theme_locks: Mutex<HashMap<String, Arc<Mutex<()>>>>,
    /// To the status thread, which calls `shell.status_changed` in order.
    statuses: Mutex<Sender<RecorderStatus>>,
    watcher: Mutex<Option<WatcherHandle>>,
}

/// Locks a mutex, recovering from poisoning (every value guarded here is consistent
/// between statements).
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|p| p.into_inner())
}

impl<R: Recording> Engine<R> {
    /// Creates the engine and its status thread.
    pub fn new(
        shell: Arc<dyn Shell>,
        settings: SettingsSource,
        fetch_theme: ThemeFetch,
    ) -> Arc<Self> {
        let (tx, rx) = mpsc::channel::<RecorderStatus>();
        let forward = shell.clone();
        let spawned = std::thread::Builder::new()
            .name("overworld-status".into())
            .spawn(move || {
                let mut last: Option<RecorderStatus> = None;
                for status in rx {
                    log_status(last.as_ref(), &status);
                    forward.status_changed(&status);
                    if let Some(reason) = newly_failed(last.as_ref(), &status) {
                        forward.recording_stopped(reason);
                    }
                    last = Some(status);
                }
            });
        if let Err(e) = spawned {
            applog::error(&format!("cannot start the status thread: {e}"));
        }
        Arc::new(Engine {
            shell,
            settings,
            fetch_theme,
            recorder: OnceLock::new(),
            no_encoder: AtomicBool::new(false),
            detection_off: AtomicBool::new(false),
            ffmpeg_missing: AtomicBool::new(false),
            reprobe: Mutex::new(None),
            probing: AtomicBool::new(false),
            lifecycle: Mutex::new(()),
            shut_down: AtomicBool::new(false),
            current: Mutex::new(None),
            target: Mutex::new(None),
            foreground: Mutex::new(None),
            start_error: Mutex::new(None),
            theme_fetches: Mutex::new(HashSet::new()),
            theme_locks: Mutex::new(HashMap::new()),
            statuses: Mutex::new(tx),
            watcher: Mutex::new(None),
        })
    }

    /// A status listener for the recorder: hands each status to the status thread and
    /// returns at once (the recorder's `on_status` must not block or call back into it).
    pub fn status_sink(&self) -> impl Fn(RecorderStatus) + Send + Sync + 'static {
        let tx = lock(&self.statuses).clone();
        move |status| {
            let _ = tx.send(status);
        }
    }

    fn publish(&self, status: RecorderStatus) {
        let _ = lock(&self.statuses).send(status);
    }

    /// Installs the recorder (once; later calls are ignored). If a game is already current
    /// (seen while the encoder was being chosen), it is recorded at its latest target, so
    /// a first start does not depend on the watcher starting after the encoder choice.
    pub fn set_recorder(&self, recorder: R) {
        let _lifecycle = lock(&self.lifecycle);
        self.install_recorder(recorder);
    }

    /// [`Engine::set_recorder`] for a caller that holds `lifecycle`.
    fn install_recorder(&self, recorder: R) {
        if self.recorder.set(recorder).is_err() {
            applog::warn("the recorder was already set");
            return;
        }
        self.no_encoder.store(false, Ordering::SeqCst);
        if self.shut_down.load(Ordering::SeqCst) {
            return;
        }
        let game = self.current_game();
        let target = lock(&self.target).clone();
        if let (Some(recorder), Some(game), Some(target)) = (self.recorder(), game, target) {
            applog::info(&format!("encoder ready; recording {}", game.name));
            self.start_recording(recorder, game, target);
        }
    }

    /// The encoders were chosen again (the user switched FFmpeg): the current game, if it
    /// is not being recorded (its start was refused during the switch), is recorded now.
    pub fn encoder_changed(&self) {
        let _lifecycle = lock(&self.lifecycle);
        let Some(recorder) = self.recorder() else { return };
        let recording = matches!(
            recorder.status(),
            RecorderStatus::Buffering { .. } | RecorderStatus::Paused { .. }
        );
        let game = self.current_game();
        let target = lock(&self.target).clone();
        if let (false, Some(game), Some(target)) = (recording, game, target) {
            applog::info(&format!("encoders chosen for the new FFmpeg; recording {}", game.name));
            self.start_recording(recorder, game, target);
        }
    }

    /// Records that no encoder works: the status is `Failed` with [`NO_ENCODER_MESSAGE`]
    /// until a re-probe (see [`Engine::set_reprobe`]) finds one.
    pub fn set_no_encoder(&self) {
        self.no_encoder.store(true, Ordering::SeqCst);
        self.publish(self.status());
    }

    /// Records that detection and recording are off for this run (the developer switch
    /// `OVERWORLD_NO_DETECTION`): the status says so instead of a plain `Idle`.
    pub fn set_detection_off(&self) {
        self.detection_off.store(true, Ordering::SeqCst);
        self.publish(self.status());
    }

    /// Whether the developer switch turned detection off for this run.
    pub fn detection_is_off(&self) -> bool {
        self.detection_off.load(Ordering::SeqCst)
    }

    /// Records whether FFmpeg is missing: while it is, the status says so (no "recording
    /// stopped" report: nothing stopped), a save is refused with
    /// [`FFMPEG_MISSING_SAVE_MESSAGE`], and no recording starts. FFmpeg arriving later is
    /// handled by installing the recorder ([`Engine::set_recorder`]), which records a game
    /// already running.
    pub fn set_ffmpeg_missing(&self, missing: bool) {
        if self.ffmpeg_missing.swap(missing, Ordering::SeqCst) != missing {
            self.publish(self.status());
        }
    }

    /// Sets how the encoders are probed again while none works: at each game start, on a
    /// thread of its own and never two at once (so a first-launch antivirus scan of ffmpeg
    /// or a driver installed meanwhile does not need an app restart). When it finds one,
    /// the recorder is installed and the current game, if any, is recorded.
    pub fn set_reprobe(&self, reprobe: Reprobe<R>) {
        *lock(&self.reprobe) = Some(reprobe);
    }

    pub fn recorder(&self) -> Option<&R> {
        self.recorder.get()
    }

    pub fn current_game(&self) -> Option<Game> {
        lock(&self.current).clone()
    }

    /// The pid of the current game's capture target, if a game is current.
    pub fn current_target_pid(&self) -> Option<u32> {
        lock(&self.current).as_ref()?;
        lock(&self.target).as_ref().map(|t| t.pid)
    }

    /// The window handle of the current game's capture target, if a game is current (used
    /// only to ask which monitor the game is on).
    pub fn current_target_hwnd(&self) -> Option<isize> {
        lock(&self.current).as_ref()?;
        lock(&self.target).as_ref().map(|t| t.hwnd)
    }

    /// The exe of the current game's capture target, if a game is current.
    pub fn current_target_exe(&self) -> Option<std::path::PathBuf> {
        lock(&self.current).as_ref()?;
        lock(&self.target).as_ref().map(|t| t.exe.clone())
    }

    /// What the header shows: no encoder, a failed start, else the recorder's own status
    /// (`Idle` while the encoder is still being chosen).
    pub fn status(&self) -> RecorderStatus {
        if self.detection_off.load(Ordering::SeqCst) {
            return RecorderStatus::Failed {
                message: DETECTION_OFF_MESSAGE.into(),
            };
        }
        if self.ffmpeg_missing.load(Ordering::SeqCst) && self.recorder().is_none() {
            return RecorderStatus::Failed {
                message: FFMPEG_MISSING_MESSAGE.into(),
            };
        }
        if self.no_encoder.load(Ordering::SeqCst) {
            return RecorderStatus::Failed {
                message: NO_ENCODER_MESSAGE.into(),
            };
        }
        if let Some(message) = lock(&self.start_error).clone() {
            return RecorderStatus::Failed { message };
        }
        self.recorder()
            .map_or(RecorderStatus::Idle, Recording::status)
    }

    /// Whether a save can be attempted now, else why not, for the message the user sees:
    /// - before first-run setup completes: "Finish setup first";
    /// - with a game current but recording off (no working encoder, or the start failed):
    ///   "Recording is off: <why>";
    /// - with no recorder and no game: `NotRecording`.
    ///
    /// Otherwise the recorder decides (see `Recorder::save_clip`).
    pub fn check_can_save(&self, settings: &Settings) -> Result<()> {
        if !settings.setup_complete {
            return Err(AppError::RecordingOff("Finish setup first".into()));
        }
        if self.ffmpeg_missing.load(Ordering::SeqCst) && self.recorder().is_none() {
            return Err(AppError::RecordingOff(FFMPEG_MISSING_SAVE_MESSAGE.into()));
        }
        let game_current = self.current_game().is_some();
        if game_current && self.no_encoder.load(Ordering::SeqCst) {
            return Err(AppError::RecordingOff(format!(
                "Recording is off: {NO_ENCODER_MESSAGE}"
            )));
        }
        if let Some(message) = lock(&self.start_error).clone().filter(|_| game_current) {
            return Err(AppError::RecordingOff(format!(
                "Recording is off: {message}"
            )));
        }
        if self.recorder().is_none() {
            return Err(AppError::NotRecording);
        }
        Ok(())
    }

    /// Handles one watcher event. Events may arrive out of order (a watcher iteration that
    /// panicked can lose one): a stop or retarget with no current game does nothing, and a
    /// start while another game is current replaces it.
    pub fn on_detect(self: &Arc<Self>, event: DetectEvent) {
        match event {
            DetectEvent::GameStarted { game, target } => self.game_started(game, target),
            DetectEvent::TargetChanged { target } => {
                let _lifecycle = lock(&self.lifecycle);
                if lock(&self.current).is_none() {
                    applog::warn("target change without a current game ignored");
                    return;
                }
                applog::info(&format!(
                    "capture target changed: pid {}, {}x{}, monitor {}",
                    target.pid, target.width, target.height, target.monitor_index
                ));
                *lock(&self.target) = Some(target.clone());
                if let Some(recorder) = self.recorder() {
                    let session_failed = matches!(recorder.status(), RecorderStatus::Failed { .. })
                        && lock(&self.start_error).is_none();
                    if session_failed {
                        // A failed session would start over with the settings it began with;
                        // a fresh start uses the current ones (which may have changed).
                        if let Some(game) = self.current_game() {
                            applog::info("capture target changed after a failure; starting the recording again");
                            self.start_recording(recorder, game, target);
                        }
                    } else if let Err(e) = recorder.retarget(target) {
                        applog::error(&format!("retarget failed: {e}"));
                    }
                }
            }
            DetectEvent::GameStopped => self.game_stopped(),
        }
    }

    fn game_started(self: &Arc<Self>, game: Game, target: CaptureTarget) {
        let lifecycle = lock(&self.lifecycle);
        let previous = {
            let mut current = lock(&self.current);
            let previous = current.replace(game.clone());
            if previous.as_ref().is_none_or(|p| p.id != game.id) {
                // Another game: its foreground state is not known yet (the watcher reports
                // it right after the start).
                *lock(&self.foreground) = None;
            }
            if previous.as_ref().is_some_and(|p| p.id != game.id) {
                // The old game's theme must not linger while the new one is fetched. Under
                // the lock: a fetch of the new game finishing now emits after this.
                self.shell.theme_changed(&theme::default_theme());
            }
            previous
        };
        *lock(&self.target) = Some(target.clone());
        if let Some(previous) = previous {
            applog::warn(&format!(
                "{} started while {} was current; recording switches to it",
                game.name, previous.name
            ));
        }
        applog::info(&format!(
            "game started: {} ({}), pid {}, {}x{}",
            game.name, game.id, target.pid, target.width, target.height
        ));
        if let Some(recorder) = self.recorder() {
            self.start_recording(recorder, game.clone(), target);
        } else if self.ffmpeg_missing.load(Ordering::SeqCst) {
            applog::info("not recording: FFmpeg is needed; recording starts once it is there");
        } else if self.no_encoder.load(Ordering::SeqCst) {
            self.reprobe_in_background();
        } else {
            applog::info(
                "not recording yet: the encoder is still being chosen; recording starts when it is",
            );
        }
        drop(lifecycle);
        self.request_theme(game);
    }

    /// Starts recording `game`, showing why if that fails; true if it started. The caller
    /// holds `lifecycle`.
    fn start_recording(&self, recorder: &R, game: Game, target: CaptureTarget) -> bool {
        if self.shut_down.load(Ordering::SeqCst) {
            applog::info("not recording: the app is shutting down");
            return false;
        }
        // Read now, so frame rate, height and bitrate changes apply from this start.
        let settings = (self.settings)();
        if !settings.setup_complete {
            applog::info(
                "not recording: first-run setup is not complete; recording starts when it is",
            );
            return false;
        }
        let had_error = lock(&self.start_error).take().is_some();
        let game_is_foreground = lock(&self.foreground).unwrap_or(true);
        if let Err(e) = recorder.start(game, target, &settings, game_is_foreground) {
            let message = format!("Recording could not start: {e}");
            applog::error(&message);
            *lock(&self.start_error) = Some(message);
            self.publish(self.status());
            false
        } else {
            if had_error {
                self.publish(self.status());
            }
            true
        }
    }

    /// Probes the encoders again on a thread of its own, unless no re-probe is set or one
    /// is already running. The caller holds `lifecycle`.
    fn reprobe_in_background(self: &Arc<Self>) {
        let Some(reprobe) = lock(&self.reprobe).clone() else {
            applog::warn("not recording: no working video encoder");
            return;
        };
        if self.probing.swap(true, Ordering::SeqCst) {
            applog::info("not recording yet: the encoders are being probed again");
            return;
        }
        applog::info("no working video encoder: probing the encoders again");
        let engine = self.clone();
        let spawned = std::thread::Builder::new()
            .name("overworld-reprobe".into())
            .spawn(move || {
                let found = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| reprobe()))
                    .unwrap_or_else(|_| {
                        applog::error("the encoder re-probe panicked");
                        None
                    });
                engine.reprobe_finished(found);
            });
        if let Err(e) = spawned {
            self.probing.store(false, Ordering::SeqCst);
            applog::error(&format!("cannot start the encoder re-probe: {e}"));
        }
    }

    /// Installs the recorder a re-probe built and records the current game, if any.
    fn reprobe_finished(&self, found: Option<R>) {
        let _lifecycle = lock(&self.lifecycle);
        self.probing.store(false, Ordering::SeqCst);
        let Some(recorder) = found else {
            applog::warn("still no working video encoder; probing again at the next game start");
            return;
        };
        applog::info("an encoder works now");
        self.install_recorder(recorder);
        self.publish(self.status());
    }

    fn game_stopped(&self) {
        let _lifecycle = lock(&self.lifecycle);
        if lock(&self.current).is_none() {
            applog::warn("game stop without a current game ignored");
            return;
        }
        applog::info("game stopped");
        if let Some(recorder) = self.recorder() {
            recorder.stop();
            recorder.idle();
        }
        if lock(&self.start_error).take().is_some() {
            self.publish(self.status());
        }
        *lock(&self.target) = None;
        *lock(&self.foreground) = None;
        let mut current = lock(&self.current);
        *current = None;
        // Under the lock: a theme fetch finishing now cannot emit after this.
        self.shell.theme_changed(&theme::default_theme());
    }

    /// Fetches `game`'s theme on a thread of its own and shows it if the game is still
    /// current then. While a fetch for the game runs, another is not started: the running
    /// one shows its result if the game is current when it ends.
    fn request_theme(self: &Arc<Self>, game: Game) {
        if !lock(&self.theme_fetches).insert(game.id.clone()) {
            return;
        }
        let engine = self.clone();
        let id = game.id.clone();
        let spawned = std::thread::Builder::new()
            .name("overworld-theme".into())
            .spawn(move || {
                let fetched = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    engine.theme_for_game(&game)
                }));
                lock(&engine.theme_fetches).remove(&game.id);
                let theme = match fetched {
                    Ok(theme) => theme,
                    Err(_) => {
                        applog::error(&format!("theme fetch for {} panicked", game.name));
                        return;
                    }
                };
                let current = lock(&engine.current);
                if current.as_ref().is_some_and(|g| g.id == game.id) {
                    engine.shell.theme_changed(&theme);
                }
            });
        if let Err(e) = spawned {
            lock(&self.theme_fetches).remove(&id);
            applog::error(&format!("cannot start a theme fetch: {e}"));
        }
    }

    /// `game`'s theme, fetched under the game's lock: waits while another fetch of the same
    /// game runs (the engine's after a game start, or another UI request).
    pub fn theme_for_game(&self, game: &Game) -> Theme {
        let game_lock = lock(&self.theme_locks)
            .entry(game.id.clone())
            .or_default()
            .clone();
        let _serialised = lock(&game_lock);
        (self.fetch_theme)(game)
    }

    /// The watcher's foreground report: pauses or resumes monitor capture, and is
    /// remembered so a later start of this game's recording begins in the same state. Under
    /// `lifecycle`, so it cannot fall between a restart's end of the old session and its start
    /// of the new one.
    pub fn on_foreground(&self, game_is_foreground: bool) {
        let _lifecycle = lock(&self.lifecycle);
        *lock(&self.foreground) = Some(game_is_foreground);
        if let Some(recorder) = self.recorder() {
            recorder.set_foreground(game_is_foreground);
        }
    }

    /// Applies a settings change to a running recording: the clip length at once, audio
    /// sources through the recorder (which restarts only for a new slot layout). A change of
    /// frame rate, height or bitrate restarts a running recording with the new settings at
    /// once (see [`Engine::restart_for_video_settings`]); the new session also takes the
    /// clip length and audio sources from them. `next` must already be what the settings
    /// source returns (the recording reads it when it starts).
    ///
    /// When first-run setup completes while a game is current, that game's recording starts
    /// (nothing is recorded before setup is complete).
    pub fn settings_changed(&self, previous: &Settings, next: &Settings) {
        let Some(recorder) = self.recorder() else {
            return;
        };
        if next.setup_complete && !previous.setup_complete {
            let _lifecycle = lock(&self.lifecycle);
            let game = self.current_game();
            let target = lock(&self.target).clone();
            if let (Some(game), Some(target)) = (game, target) {
                applog::info(&format!("setup complete; recording {}", game.name));
                self.start_recording(recorder, game, target);
            }
        } else if video_settings_changed(previous, next)
            && self.restart_for_video_settings(recorder)
        {
            return;
        }
        if next.clip_seconds != previous.clip_seconds {
            recorder.set_clip_seconds(next.clip_seconds);
        }
        if next.audio != previous.audio {
            recorder.update_audio(next.audio.clone());
        }
    }

    /// Restarts the recording of the current game with the current settings, if a game is
    /// being recorded (buffering, or paused in the background) and setup is complete: the
    /// usual start path under `lifecycle`, which replaces the running session and so clears
    /// its buffer. A save already in progress finishes on the old footage (the old buffer
    /// is deleted only after it). Tells the user once it has restarted; a failed start is
    /// shown and reported like any other. True if a start was attempted.
    fn restart_for_video_settings(&self, recorder: &R) -> bool {
        let _lifecycle = lock(&self.lifecycle);
        let game = self.current_game();
        let target = lock(&self.target).clone();
        let (Some(game), Some(target)) = (game, target) else {
            return false;
        };
        let recording = matches!(
            recorder.status(),
            RecorderStatus::Buffering { .. } | RecorderStatus::Paused { .. }
        );
        if !recording || lock(&self.start_error).is_some() || self.shut_down.load(Ordering::SeqCst)
        {
            return false;
        }
        applog::info(&format!(
            "video settings changed; restarting the recording of {} (the buffer starts again)",
            game.name
        ));
        if self.start_recording(recorder, game, target) {
            self.shell.recording_restarted();
        }
        true
    }

    /// Starts the game watcher, feeding this engine. `build_catalogue` lists the games to
    /// look for ([`watcher::installed_games`] in the app).
    pub fn start_watcher(
        self: &Arc<Self>,
        build_catalogue: impl Fn(&[PathBuf]) -> Vec<Game> + Send + 'static,
    ) {
        let settings = self.settings.clone();
        let on_event = self.clone();
        let on_foreground = self.clone();
        let handle = watcher::spawn_with_catalogue(
            build_catalogue,
            move || settings(),
            move |event| on_event.on_detect(event),
            move |fg| on_foreground.on_foreground(fg),
        );
        *lock(&self.watcher) = Some(handle);
    }

    /// Stops the watcher (waiting for its poll in progress), then the recording.
    /// After this no recording starts, also not from a re-probe that ends later.
    pub fn shutdown(&self) {
        // Before taking `lifecycle`: the watcher's poll in progress may be waiting for it.
        let watcher = lock(&self.watcher).take();
        drop(watcher);
        let _lifecycle = lock(&self.lifecycle);
        self.shut_down.store(true, Ordering::SeqCst);
        if let Some(recorder) = self.recorder() {
            recorder.stop();
        }
    }
}

/// Whether a change from `previous` to `next` affects the video encode of a recording: frame
/// rate, maximum height or bitrate (picture quality).
fn video_settings_changed(previous: &Settings, next: &Settings) -> bool {
    previous.fps != next.fps
        || previous.max_height != next.max_height
        || previous.bitrate != next.bitrate
}

/// The reason of `status` if it is a failure that `last` was not (so a failure is reported
/// once, not again while it lasts).
/// The developer switch's status (see [`Engine::set_detection_off`]) and a missing FFmpeg are
/// no failures: nothing stopped, so they are not reported.
fn newly_failed<'a>(last: Option<&RecorderStatus>, status: &'a RecorderStatus) -> Option<&'a str> {
    match (last, status) {
        (Some(RecorderStatus::Failed { .. }), _) => None,
        (_, RecorderStatus::Failed { message })
            if message == DETECTION_OFF_MESSAGE || message == FFMPEG_MISSING_MESSAGE =>
        {
            None
        }
        (_, RecorderStatus::Failed { message }) => Some(message),
        _ => None,
    }
}

/// Logs a status change: every failure, and each change of state.
fn log_status(last: Option<&RecorderStatus>, status: &RecorderStatus) {
    match status {
        RecorderStatus::Failed { message }
            if message == DETECTION_OFF_MESSAGE || message == FFMPEG_MISSING_MESSAGE =>
        {
            applog::info(&format!("status: {message}"))
        }
        RecorderStatus::Failed { message } => applog::error(&format!("recorder failed: {message}")),
        RecorderStatus::Buffering {
            game,
            encoder,
            audio,
            missing_audio,
            ..
        } => {
            if last != Some(status) {
                applog::info(&format!(
                    "recorder buffering {} with {} (game audio: {audio}, missing: {missing_audio:?})",
                    game.name,
                    encoder::ffmpeg_name(encoder.clone())
                ));
            }
        }
        RecorderStatus::Paused { game } => {
            applog::info(&format!("recorder paused ({})", game.name))
        }
        RecorderStatus::Idle => applog::info("recorder idle"),
    }
}

/// What [`init_recorder`] needs besides the settings.
#[derive(Clone)]
pub struct RecorderInit {
    pub ffmpeg: PathBuf,
    /// `ffmpeg -version`: part of the encoder cache's key, so another FFmpeg probes again.
    pub ffmpeg_version: String,
    pub buffer_root: PathBuf,
    pub encoder_cache: PathBuf,
    pub app_version: String,
}

/// Chooses the encoder (cached for this driver and app version, else probed, which can
/// take up to ~40 s), logging the choice and every rejected encoder with its reason, then
/// creates the recorder. With no working encoder the status becomes `Failed`
/// ([`NO_ENCODER_MESSAGE`]), no recorder is created, and the engine probes again at the
/// next game start (see [`Engine::set_reprobe`]). Call on a background thread.
pub fn init_recorder(engine: &Arc<Engine<Recorder>>, init: RecorderInit) {
    if engine.recorder().is_some() {
        return;
    }
    if let Some(recorder) = choose_recorder(engine, init.clone()) {
        engine.set_recorder(recorder);
        return;
    }
    // A weak link: the engine keeps the re-probe, which must not keep the engine alive.
    let weak = Arc::downgrade(engine);
    engine.set_reprobe(Arc::new(move || {
        let engine = weak.upgrade()?;
        choose_recorder(&engine, init.clone())
    }));
    engine.set_no_encoder();
}

/// The user switched FFmpeg while a recorder exists: chooses the encoders again with the new
/// FFmpeg (cached per FFmpeg version, else probed) and hands the result to the recorder,
/// which refuses to start meanwhile (see [`Recorder::begin_ffmpeg_switch`]); then records the
/// current game if its start was refused. Blocks; call on a background thread.
pub fn switch_ffmpeg(engine: &Arc<Engine<Recorder>>, init: RecorderInit) {
    let Some(recorder) = engine.recorder() else { return };
    let chosen = choose_encoder(engine, &init).map(|(setup, _modes)| setup);
    if chosen.is_none() {
        applog::error(&format!(
            "no video encoder works with the new FFmpeg ({}): recording is off until another is chosen",
            init.ffmpeg.display()
        ));
    }
    recorder.finish_ffmpeg_switch(chosen);
    engine.encoder_changed();
}

/// Chooses the encoder and builds the recorder; `None` when no encoder works. Blocks.
fn choose_recorder(engine: &Arc<Engine<Recorder>>, init: RecorderInit) -> Option<Recorder> {
    let (setup, modes) = choose_encoder(engine, &init)?;
    let deps = RecorderDeps {
        ffmpeg: setup.ffmpeg,
        buffer_root: init.buffer_root,
        encoder: setup.encoder,
        rate_control: setup.rate_control,
        modes,
        quality_reprobe: setup.quality_reprobe,
    };
    Some(Recorder::new(deps, engine.status_sink()))
}

/// Chooses the encoder for `init.ffmpeg` and the capture modes; `None` when no encoder
/// works. Blocks.
fn choose_encoder(
    engine: &Arc<Engine<Recorder>>,
    init: &RecorderInit,
) -> Option<(crate::recorder::EncoderSetup, (crate::types::CaptureMode, crate::types::AudioMode))> {
    let driver = encoder::gpu_driver_version();
    let key = encoder::cache_key(&driver, &format!("{} ffmpeg {}", init.app_version, init.ffmpeg_version));
    if driver.is_empty() {
        applog::warn("GPU driver version unknown: probing encoders without the cache");
    }
    let ffmpeg = init.ffmpeg.clone();
    // Encoders whose quality probe failed for a reason other than a rejection.
    let transient = Mutex::new(Vec::<&str>::new());
    let chosen = encoder::cached_or_select(&init.encoder_cache, &key, |e, mode| {
        let result = encoder::probe_with_reason(&ffmpeg, e.clone(), mode);
        if let Err(reason) = &result {
            let rejected = encoder::is_encoder_rejection(reason);
            let what = match (mode, rejected) {
                (RateControl::Quality, true) => "its quality mode (trying constant bitrate next)",
                (RateControl::Quality, false) => {
                    lock(&transient).push(encoder::ffmpeg_name(e.clone()));
                    "its quality mode, not as a rejection (trying constant bitrate now, the quality mode again later)"
                }
                (RateControl::Constant, _) => "constant bitrate",
            };
            applog::warn(&format!(
                "encoder {} failed in {what}: {reason}",
                encoder::ffmpeg_name(e)
            ));
        }
        result
    });
    let Some((chosen, rate_control)) = chosen else {
        applog::error(&format!(
            "no working video encoder (ffmpeg: {}); probing again when a game starts",
            init.ffmpeg.display()
        ));
        return None;
    };
    let modes = platform::modes_for_build(
        platform::windows_build(),
        (engine.settings)().force_legacy_capture,
    );
    applog::info(&format!(
        "encoder chosen: {} with {rate_control:?} rate control (driver {driver:?}); capture {:?}, audio {:?}",
        encoder::ffmpeg_name(chosen.clone()),
        modes.0,
        modes.1
    ));
    let retry_quality = rate_control == RateControl::Constant
        && lock(&transient).contains(&encoder::ffmpeg_name(chosen.clone()));
    let quality_reprobe: Option<crate::recorder::QualityReprobe> = retry_quality.then(|| {
        let (ffmpeg, cache, encoder) = (init.ffmpeg.clone(), init.encoder_cache.clone(), chosen.clone());
        Arc::new(move |cancel: &std::sync::atomic::AtomicBool| match encoder::probe_with_reason_cancellable(
            &ffmpeg,
            encoder.clone(),
            RateControl::Quality,
            cancel,
        ) {
            Err(reason) if cancel.load(Ordering::SeqCst) => {
                applog::info(&format!("quality re-probe stopped: a recording is starting ({reason})"));
                false
            }
            Ok(()) => {
                applog::info(&format!(
                    "{} works in its quality mode now: using it from the next recording",
                    encoder::ffmpeg_name(encoder.clone())
                ));
                encoder::cache_choice(&cache, &key, encoder.clone(), RateControl::Quality);
                true
            }
            Err(reason) => {
                applog::warn(&format!(
                    "{} still fails in its quality mode: {reason}",
                    encoder::ffmpeg_name(encoder.clone())
                ));
                false
            }
        }) as crate::recorder::QualityReprobe
    });
    let setup = crate::recorder::EncoderSetup {
        ffmpeg: init.ffmpeg.clone(),
        encoder: chosen,
        rate_control,
        quality_reprobe,
    };
    Some((setup, modes))
}

impl Engine<Recorder> {
    /// Saves the last `settings.clip_seconds` of the recording: the game it belongs to and
    /// the saved clip. Refused as [`Engine::check_can_save`] says; `NotRecording` when
    /// nothing is recorded.
    pub fn save_clip(&self, settings: &Settings, thumbs_dir: &Path) -> Result<(Game, SavedClip)> {
        self.check_can_save(settings)?;
        let recorder = self.recorder().ok_or(AppError::NotRecording)?;
        let game = match recorder.status() {
            RecorderStatus::Buffering { game, .. } | RecorderStatus::Paused { game } => Some(game),
            _ => self.current_game(),
        }
        .ok_or(AppError::NotRecording)?;
        let saved = recorder.save_clip(settings, thumbs_dir)?;
        Ok((game, saved))
    }
}

/// The app's theme fetch: the cached theme if there is one (themes are cached only on
/// definitive answers), else [`theme::theme_for`] run to completion on the calling thread.
pub fn fetch_theme_blocking(cache_dir: PathBuf) -> ThemeFetch {
    Arc::new(move |game: &Game| {
        if let Some(theme) = theme::cached(&game.id, &cache_dir) {
            return theme;
        }
        let theme = tauri::async_runtime::block_on(theme::theme_for(game, &cache_dir));
        let artwork = [&theme.hero_path, &theme.cover_path, &theme.logo_path]
            .iter()
            .filter(|p| p.is_some())
            .count();
        applog::info(&format!(
            "theme for {}: {artwork} of 3 artwork images",
            game.name
        ));
        theme
    })
}
