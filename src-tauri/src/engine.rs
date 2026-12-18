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
use crate::desktop::{self, Screen};
use crate::detect::watcher::{self, WatcherHandle};
use crate::encoder::{self, RateControl};
use crate::error::{AppError, Result};
use crate::platform;
use crate::recorder::{Recorder, RecorderDeps, SavedClip};
use crate::theme;
use crate::types::{
    AudioSettings, CaptureTarget, DesktopStatus, DetectEvent, Game, RecorderStatus, Settings,
    Theme,
};

mod revive;
#[cfg(test)]
mod e2e_tests;
#[cfg(test)]
mod tests;

use revive::Revive;

/// Status message when no encoder passed its probe.
pub const NO_ENCODER_MESSAGE: &str = "No working video encoder";
/// The header's status while the developer switch `OVERWORLD_NO_DETECTION` is set.
pub const DETECTION_OFF_MESSAGE: &str = "Detection off (developer switch)";
/// The header's status (and the tray tooltip's) while FFmpeg is not there.
pub const FFMPEG_MISSING_MESSAGE: &str = "FFmpeg is needed to record";
/// What a save gets while FFmpeg is not there.
pub const FFMPEG_MISSING_SAVE_MESSAGE: &str =
    "Clip not saved: FFmpeg is needed to record. Download it in Overworld's window.";
/// The status while desktop capture is on but Windows lists no screen it can record.
pub const NO_SCREEN_MESSAGE: &str = "No screen to record";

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
    /// Starts (or restarts) desktop capture of the screen `target` describes (see
    /// [`Recorder::start_desktop`]).
    fn start_desktop(
        &self,
        target: CaptureTarget,
        desktop: DesktopStatus,
        settings: &Settings,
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
    fn start_desktop(
        &self,
        target: CaptureTarget,
        desktop: DesktopStatus,
        settings: &Settings,
    ) -> Result<()> {
        Recorder::start_desktop(self, target, desktop, settings)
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
/// Lists the screens desktop capture can record ([`crate::platform::list_screens`] in the
/// app). Quick; called under `lifecycle`.
pub type ScreenSource = Arc<dyn Fn() -> Vec<Screen> + Send + Sync>;

/// Where a screenshot's picture comes from: the same thing the recorder captures.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShotSource {
    /// A game's window (a game's recording): its handle, and the DXGI output index of its
    /// screen (what the recorder captures in Monitor mode).
    Window { hwnd: isize, monitor_index: u32 },
    /// A whole screen (desktop capture): its DXGI output index on the first adapter.
    Screen { output_index: u32 },
}

/// What a screenshot taken now captures, and the game it is filed under (the one a clip
/// saved at that moment would be filed under).
#[derive(Debug, Clone, PartialEq)]
pub struct ShotTarget {
    pub source: ShotSource,
    pub game: Game,
}

/// The screen a desktop-capture session was started on.
#[derive(Debug, Clone, PartialEq)]
struct RecordedScreen {
    id: String,
    output_index: u32,
    /// The chosen screen was missing: this is the primary instead.
    missing: bool,
}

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
    /// Shared with the status thread, which names it in a desktop recording's status.
    current: Arc<Mutex<Option<Game>>>,
    /// Lists the screens for desktop capture.
    screens: Mutex<ScreenSource>,
    /// Desktop capture was started on this screen (and has not been stopped or replaced
    /// by a game's recording since). Written under `lifecycle`.
    desktop: Mutex<Option<RecordedScreen>>,
    /// FFmpeg is being replaced or switched: desktop capture is stopped and does not start
    /// (see [`Engine::hold_desktop`]). Written under `lifecycle`.
    desktop_held: AtomicBool,
    /// When a desktop or game recording that stopped working is started again (see
    /// [`Engine::check_recording`]). Written under `lifecycle`.
    revive: Mutex<Revive>,
    /// Set while a recording is being brought back: its failures are shown in the status
    /// but not reported again as "recording stopped" (the first one was). Shared with the
    /// status thread.
    quiet_failures: Arc<AtomicBool>,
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
        let current: Arc<Mutex<Option<Game>>> = Arc::default();
        let attributed = current.clone();
        let quiet_failures = Arc::new(AtomicBool::new(false));
        let quiet = quiet_failures.clone();
        let spawned = std::thread::Builder::new()
            .name("overworld-status".into())
            .spawn(move || {
                let mut last: Option<RecorderStatus> = None;
                for status in rx {
                    let game = lock(&attributed).clone();
                    let status = attributed_status(status, game);
                    log_status(last.as_ref(), &status);
                    forward.status_changed(&status);
                    if let Some(reason) = newly_failed(last.as_ref(), &status) {
                        if quiet.load(Ordering::SeqCst) {
                            applog::info("the recording failed again; it is started again later");
                        } else {
                            forward.recording_stopped(reason);
                        }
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
            current,
            screens: Mutex::new(Arc::new(crate::platform::list_screens)),
            desktop: Mutex::new(None),
            desktop_held: AtomicBool::new(false),
            revive: Mutex::new(Revive::default()),
            quiet_failures,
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
        if let Some(recorder) = self.recorder().filter(|_| desktop_wanted(&(self.settings)())) {
            applog::info("encoder ready; recording the desktop");
            self.start_desktop_recording(recorder);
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
        // The switch is over: desktop capture may record again (see `hold_desktop`).
        self.desktop_held.store(false, Ordering::SeqCst);
        let Some(recorder) = self.recorder() else { return };
        let recording = matches!(
            recorder.status(),
            RecorderStatus::Buffering { .. } | RecorderStatus::Paused { .. }
        );
        if desktop_wanted(&(self.settings)()) {
            if !recording {
                applog::info("encoders chosen for the new FFmpeg; recording the desktop");
                self.start_desktop_recording(recorder);
            }
            return;
        }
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

    /// Sets how the screens for desktop capture are listed (the app's default is
    /// [`crate::platform::list_screens`]; tests use fakes).
    pub fn set_screen_source(&self, source: ScreenSource) {
        *lock(&self.screens) = source;
    }

    /// Whether a desktop-capture session was started and not stopped or replaced since.
    fn desktop_active(&self) -> bool {
        lock(&self.desktop).is_some()
    }

    /// Whether a game is being recorded now: its window, or the screen in desktop capture
    /// while a game is detected. A desktop recording with no game detected is not: it does
    /// not keep the update install or an FFmpeg switch waiting (they stop it; see
    /// [`Engine::hold_desktop`] and [`Engine::shutdown`]).
    pub fn records_a_game(&self) -> bool {
        match self.recorder().map(Recording::status) {
            Some(RecorderStatus::Buffering { desktop: Some(_), .. }) => self.current_game().is_some(),
            Some(RecorderStatus::Buffering { .. } | RecorderStatus::Paused { .. }) => true,
            _ => false,
        }
    }

    /// FFmpeg is about to be replaced or switched (nothing else keeps it busy, see
    /// [`Engine::records_a_game`]): a desktop recording stops, and desktop capture does not
    /// start again until the switch is over ([`Engine::encoder_changed`]) or given up
    /// ([`Engine::release_desktop`]). Nothing to do without a recorder (nothing records).
    pub fn hold_desktop(&self) {
        let _lifecycle = lock(&self.lifecycle);
        let Some(recorder) = self.recorder() else { return };
        if self.desktop_held.swap(true, Ordering::SeqCst) || !self.desktop_active() {
            return;
        }
        applog::info("FFmpeg is being replaced: the desktop recording stops until that is done");
        *lock(&self.desktop) = None;
        recorder.stop();
        self.publish(self.status());
    }

    /// Ends [`Engine::hold_desktop`] when FFmpeg was not replaced after all (the replacement
    /// failed or was given up): desktop capture, if on, records again.
    pub fn release_desktop(&self) {
        let _lifecycle = lock(&self.lifecycle);
        if !self.desktop_held.swap(false, Ordering::SeqCst) {
            return;
        }
        let Some(recorder) = self.recorder() else { return };
        if desktop_wanted(&(self.settings)()) && !self.desktop_running(recorder) {
            applog::info("FFmpeg was not replaced; recording the desktop again");
            self.start_desktop_recording(recorder);
        }
    }

    /// Whether the desktop recording runs (started, and neither failed nor stopped since).
    fn desktop_running(&self, recorder: &R) -> bool {
        self.desktop_active()
            && lock(&self.start_error).is_none()
            && matches!(
                recorder.status(),
                RecorderStatus::Buffering { .. } | RecorderStatus::Paused { .. }
            )
    }

    /// Starts a desktop recording that is not running again, if its restart schedule says so
    /// (`now`: at once, outside the schedule). Its failures meanwhile are not reported again.
    /// The caller holds `lifecycle`.
    fn revive_desktop(&self, recorder: &R, now: bool) {
        let due = {
            let mut revive = lock(&self.revive);
            if now {
                revive.restarted();
                true
            } else {
                revive.due()
            }
        };
        if !due {
            return;
        }
        let why = match (lock(&self.start_error).clone(), recorder.status()) {
            (Some(message), _) | (None, RecorderStatus::Failed { message }) => message,
            _ => "it stopped".into(),
        };
        applog::info(&format!("the desktop recording is not running ({why}); starting it again"));
        self.quiet_failures.store(true, Ordering::SeqCst);
        self.start_desktop_recording(recorder);
    }

    /// Back to the normal reports of failures (a recording ran steadily, or another kind of
    /// recording starts). The caller holds `lifecycle`.
    fn end_revive(&self) {
        *lock(&self.revive) = Revive::default();
        self.quiet_failures.store(false, Ordering::SeqCst);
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
    /// (`Idle` while the encoder is still being chosen). A desktop recording is attributed
    /// to the current game, or to the "Desktop" entry without one. The developer switch's
    /// status does not hide desktop capture, which records under it.
    pub fn status(&self) -> RecorderStatus {
        if self.detection_off.load(Ordering::SeqCst) && !desktop_wanted(&(self.settings)()) {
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
        let status = self
            .recorder()
            .map_or(RecorderStatus::Idle, Recording::status);
        attributed_status(status, self.current_game())
    }

    /// Whether a save can be attempted now, else why not, for the message the user sees:
    /// - before first-run setup completes: "Finish setup first";
    /// - with a game current or desktop capture on, but recording off (no working encoder,
    ///   or the start failed): "Recording is off: <why>";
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
        let game_current = self.current_game().is_some() || desktop_wanted(settings);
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
                if desktop_wanted(&(self.settings)()) {
                    // The whole screen is recorded; the game's window does not matter.
                    return;
                }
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
            if desktop_wanted(&(self.settings)()) {
                self.desktop_game_started(recorder);
            } else {
                // A game's start begins afresh: its failures are reported.
                self.end_revive();
                self.start_recording(recorder, game.clone(), target);
            }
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

    /// A game started while desktop capture is on: the recording goes on and is attributed
    /// to the game from now on. A desktop recording that is not running (its start failed,
    /// or its session failed) is started again. The caller holds `lifecycle`.
    fn desktop_game_started(&self, recorder: &R) {
        let running = self.desktop_active()
            && matches!(
                recorder.status(),
                RecorderStatus::Buffering { .. } | RecorderStatus::Paused { .. }
            );
        if running {
            applog::info("the desktop recording goes on, attributed to the game");
            self.publish(self.status());
        } else {
            self.start_desktop_recording(recorder);
        }
    }

    /// Starts (or restarts) desktop capture of the chosen screen, or the primary screen if
    /// the chosen one is not connected; shows why if that fails. True if it started. The
    /// caller holds `lifecycle`.
    fn start_desktop_recording(&self, recorder: &R) -> bool {
        if self.shut_down.load(Ordering::SeqCst) {
            applog::info("not recording: the app is shutting down");
            return false;
        }
        if self.desktop_held.load(Ordering::SeqCst) {
            applog::info("not recording the desktop yet: FFmpeg is being replaced");
            return false;
        }
        let settings = (self.settings)();
        if !settings.setup_complete {
            applog::info("not recording: first-run setup is not complete");
            return false;
        }
        let list = lock(&self.screens).clone();
        let screens = list();
        let had_error = lock(&self.start_error).take().is_some();
        let wanted = settings.desktop_monitor.as_deref();
        let Some((screen, missing)) = desktop::choose_screen(&screens, wanted) else {
            applog::error("desktop capture: Windows lists no screen to record");
            *lock(&self.desktop) = None;
            *lock(&self.start_error) = Some(NO_SCREEN_MESSAGE.into());
            self.publish(self.status());
            return false;
        };
        if missing {
            applog::warn(&format!(
                "the chosen screen {} is not connected; recording the primary screen meanwhile",
                wanted.unwrap_or_default()
            ));
        }
        applog::info(&format!(
            "recording the desktop: {} ({}x{}, output {})",
            screen.monitor.name, screen.monitor.width, screen.monitor.height, screen.output_index
        ));
        let target = desktop::target_for(&screen);
        let status = DesktopStatus { monitor_missing: missing };
        if let Err(e) = recorder.start_desktop(target, status, &settings) {
            let message = format!("Recording could not start: {e}");
            applog::error(&message);
            *lock(&self.desktop) = None;
            *lock(&self.start_error) = Some(message);
            self.publish(self.status());
            return false;
        }
        *lock(&self.desktop) = Some(RecordedScreen {
            id: screen.monitor.id,
            output_index: screen.output_index,
            missing,
        });
        if had_error {
            self.publish(self.status());
        }
        true
    }

    /// Desktop capture was turned on or off, or another screen chosen: records the screen,
    /// or (off) the current game's window as before, or nothing without a game. Tells the
    /// user when a running recording was replaced (its buffer starts again).
    fn switch_desktop(&self, recorder: &R, on: bool) {
        let _lifecycle = lock(&self.lifecycle);
        if self.shut_down.load(Ordering::SeqCst) {
            return;
        }
        let was_recording = matches!(
            recorder.status(),
            RecorderStatus::Buffering { .. } | RecorderStatus::Paused { .. }
        ) && lock(&self.start_error).is_none();
        // The user chose: whatever failed before starts afresh, and failures are reported.
        self.end_revive();
        let started = if on {
            applog::info("desktop capture on: recording the whole screen");
            self.start_desktop_recording(recorder)
        } else {
            applog::info("desktop capture off: recording games' windows only");
            *lock(&self.desktop) = None;
            let game = self.current_game();
            let target = lock(&self.target).clone();
            if let (Some(game), Some(target)) = (game, target) {
                self.start_recording(recorder, game, target)
            } else {
                recorder.stop();
                recorder.idle();
                lock(&self.start_error).take();
                self.publish(self.status());
                false
            }
        };
        if was_recording && started {
            self.shell.recording_restarted();
        }
    }

    /// Called every few seconds while desktop capture is on:
    /// - a change of the screens (the chosen one unplugged or plugged back in, outputs
    ///   renumbered) restarts it on the right screen; with no screen at its start, it starts
    ///   once one appears. An empty list (Windows may report none for a moment while
    ///   displays change) changes nothing;
    /// - a recording that is not running (its session failed, or its start did) is started
    ///   again: three times at once, then further apart (see `revive.rs`). The failure is
    ///   shown meanwhile. Not while FFmpeg is being replaced.
    pub fn check_desktop_screen(&self) {
        let _lifecycle = lock(&self.lifecycle);
        if self.shut_down.load(Ordering::SeqCst) || self.desktop_held.load(Ordering::SeqCst) {
            return;
        }
        let Some(recorder) = self.recorder() else { return };
        let settings = (self.settings)();
        if !desktop_wanted(&settings) {
            return;
        }
        let list = lock(&self.screens).clone();
        let screens = list();
        if screens.is_empty() {
            return;
        }
        let Some(recorded) = lock(&self.desktop).clone() else {
            if lock(&self.start_error).as_deref() == Some(NO_SCREEN_MESSAGE) {
                applog::info("a screen to record is there now");
                self.start_desktop_recording(recorder);
            } else {
                self.revive_desktop(recorder, false);
            }
            return;
        };
        let unchanged = desktop::choose_screen(&screens, settings.desktop_monitor.as_deref())
            .is_some_and(|(screen, missing)| {
                screen.monitor.id == recorded.id
                    && screen.output_index == recorded.output_index
                    && missing == recorded.missing
            });
        if unchanged {
            if !self.desktop_running(recorder) {
                self.revive_desktop(recorder, false);
            } else if lock(&self.revive).running() {
                applog::info("the desktop recording runs steadily again");
                self.end_revive();
            }
            return;
        }
        applog::info("the screens changed; restarting the desktop recording");
        let was_recording = matches!(
            recorder.status(),
            RecorderStatus::Buffering { .. } | RecorderStatus::Paused { .. }
        );
        if self.start_desktop_recording(recorder) && was_recording {
            self.shell.recording_restarted();
        }
    }

    /// Called every few seconds: with desktop capture on, [`Engine::check_desktop_screen`];
    /// otherwise a game's recording that is not running (its session failed after the
    /// recorder's own restarts, or its start did) is started again like a desktop one: three
    /// times at once, then further apart (see `revive.rs`), with the settings, encoder and
    /// FFmpeg of that moment. Only its first failure is reported; the failure is shown
    /// meanwhile. Not without a current game, before setup is complete, while FFmpeg is
    /// being replaced or after shutdown. A start in the background begins paused, and the
    /// latest capture target is used.
    pub fn check_recording(&self) {
        if desktop_wanted(&(self.settings)()) {
            self.check_desktop_screen();
        } else {
            self.check_game_recording();
        }
    }

    fn check_game_recording(&self) {
        let _lifecycle = lock(&self.lifecycle);
        if self.shut_down.load(Ordering::SeqCst) || self.desktop_held.load(Ordering::SeqCst) {
            return;
        }
        let Some(recorder) = self.recorder() else { return };
        if desktop_wanted(&(self.settings)()) {
            return;
        }
        let (Some(game), Some(target)) = (self.current_game(), lock(&self.target).clone()) else {
            return;
        };
        let start_error = lock(&self.start_error).clone();
        let why = match (start_error, recorder.status()) {
            (Some(message), _) | (None, RecorderStatus::Failed { message }) => message,
            (None, RecorderStatus::Buffering { .. } | RecorderStatus::Paused { .. }) => {
                if lock(&self.revive).running() {
                    applog::info(&format!("the recording of {} runs steadily again", game.name));
                    self.end_revive();
                }
                return;
            }
            // Idle: nothing was started (setup, the encoder choice); those paths start it.
            (None, _) => return,
        };
        if !(self.settings)().setup_complete || !lock(&self.revive).due() {
            return;
        }
        applog::info(&format!(
            "the recording of {} is not running ({why}); starting it again",
            game.name
        ));
        self.quiet_failures.store(true, Ordering::SeqCst);
        self.start_recording(recorder, game, target);
    }

    /// The game a save now is filed under, and whether that is not the recorder's own game
    /// (desktop capture: the game current at this moment, else the "Desktop" entry). `None`
    /// when nothing is being recorded and no game is current.
    pub fn clip_game(&self, recorder: &R) -> Option<(Game, bool)> {
        let desktop = match recorder.status() {
            RecorderStatus::Buffering { desktop: Some(_), .. } => true,
            RecorderStatus::Buffering { game, .. } | RecorderStatus::Paused { game } => {
                return Some((game, false));
            }
            _ => self.desktop_active(),
        };
        if desktop {
            Some((self.current_game().unwrap_or_else(desktop::desktop_game), true))
        } else {
            self.current_game().map(|game| (game, false))
        }
    }

    /// What a screenshot now would capture: the recorded screen and the game a clip would be
    /// filed under while desktop capture records, the game's window while a game's
    /// recording runs (also paused in the background), `None` while nothing is being
    /// recorded. Quick (a few locks), so it can run on the hotkey's path.
    pub fn screenshot_target(&self) -> Option<ShotTarget> {
        let recorder = self.recorder()?;
        match recorder.status() {
            RecorderStatus::Buffering { desktop: Some(_), .. } => {
                let screen = lock(&self.desktop).clone()?;
                Some(ShotTarget {
                    source: ShotSource::Screen {
                        output_index: screen.output_index,
                    },
                    game: self.current_game().unwrap_or_else(desktop::desktop_game),
                })
            }
            RecorderStatus::Buffering { game, .. } | RecorderStatus::Paused { game } => {
                lock(&self.current).as_ref()?;
                let target = lock(&self.target).clone()?;
                Some(ShotTarget {
                    source: ShotSource::Window {
                        hwnd: target.hwnd,
                        monitor_index: target.monitor_index,
                    },
                    game,
                })
            }
            _ => None,
        }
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
        // A game's recording replaces a desktop one.
        *lock(&self.desktop) = None;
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
        if desktop_wanted(&(self.settings)()) {
            applog::info("game stopped; the desktop recording goes on");
            *lock(&self.target) = None;
            *lock(&self.foreground) = None;
            {
                let mut current = lock(&self.current);
                *current = None;
                // Under the lock: a theme fetch finishing now cannot emit after this.
                self.shell.theme_changed(&theme::default_theme());
            }
            // A game that took the screen (exclusive full screen) may have made it fail.
            match self.recorder() {
                Some(recorder) if !self.desktop_held.load(Ordering::SeqCst) && !self.desktop_running(recorder) => {
                    self.revive_desktop(recorder, true);
                }
                _ => {}
            }
            self.publish(self.status());
            return;
        }
        applog::info("game stopped");
        self.end_revive();
        if let Some(recorder) = self.recorder() {
            *lock(&self.desktop) = None;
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
        if self.desktop_active() {
            // The whole screen is recorded whatever is in front.
            return;
        }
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
    ///
    /// Turning desktop capture on or off, or choosing another screen while it is on, switches
    /// what is recorded at once (see [`Engine::switch_desktop`]); the new session takes all
    /// the other settings too.
    pub fn settings_changed(&self, previous: &Settings, next: &Settings) {
        let Some(recorder) = self.recorder() else {
            return;
        };
        let (was_desktop, desktop) = (desktop_wanted(previous), desktop_wanted(next));
        if was_desktop != desktop
            || (desktop && previous.desktop_monitor != next.desktop_monitor)
        {
            self.switch_desktop(recorder, desktop);
            return;
        }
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
        if self.desktop_active() {
            let recording = matches!(
                recorder.status(),
                RecorderStatus::Buffering { .. } | RecorderStatus::Paused { .. }
            );
            if !recording || lock(&self.start_error).is_some() || self.shut_down.load(Ordering::SeqCst) {
                return false;
            }
            applog::info("video settings changed; restarting the desktop recording (the buffer starts again)");
            if self.start_desktop_recording(recorder) {
                self.shell.recording_restarted();
            }
            return true;
        }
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

/// Whether `settings` ask for desktop capture now (nothing records before setup completes).
fn desktop_wanted(settings: &Settings) -> bool {
    settings.desktop_capture && settings.setup_complete
}

/// `status` as the user sees it: a desktop recording is attributed to `current` (the game
/// detected now), or to the "Desktop" entry when no game is. Other statuses are unchanged.
fn attributed_status(status: RecorderStatus, current: Option<Game>) -> RecorderStatus {
    match status {
        RecorderStatus::Buffering {
            encoder,
            audio,
            mic_live,
            missing_audio,
            muted_audio,
            desktop: Some(desktop),
            interrupted,
            ..
        } => RecorderStatus::Buffering {
            game: current.unwrap_or_else(desktop::desktop_game),
            encoder,
            audio,
            mic_live,
            missing_audio,
            muted_audio,
            desktop: Some(desktop),
            interrupted,
        },
        other => other,
    }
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

/// Chooses the encoder (cached for this driver and app version, else probed, which takes
/// under 100 s, at most 70 s when probes hang; see `encoder::select`), logging the choice
/// and every rejected encoder with its reason, then creates the recorder. With no working encoder the status becomes `Failed`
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
        path: setup.path,
        remember: setup.remember,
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
    let versions = format!("{} ffmpeg {}", init.app_version, init.ffmpeg_version);
    let key = encoder::cache_key(&driver, &versions);
    if driver.is_empty() {
        applog::warn("GPU driver version unknown: probing encoders without the cache");
    }
    let ffmpeg = init.ffmpeg.clone();
    // Encoders and paths whose quality probe failed for a reason other than a rejection.
    let transient = Mutex::new(Vec::<(&str, encoder::InputPath)>::new());
    let chosen = encoder::cached_or_select(&init.encoder_cache, &key, |e, path, mode| {
        let result = encoder::probe_with_reason(&ffmpeg, e.clone(), path, mode);
        if let Err(reason) = &result {
            let outcome = encoder::ProbeResult::from(Err::<(), _>(reason.clone()));
            let what = match (mode, outcome) {
                (_, encoder::ProbeResult::TimedOut) => {
                    if mode == RateControl::Quality {
                        lock(&transient).push((encoder::ffmpeg_name(e.clone()), path));
                    }
                    "a test encode that hung (a second hang ends this encoder's tests; \
                     nothing is cached, so the next start tests again)"
                }
                (RateControl::Quality, encoder::ProbeResult::Rejected) => {
                    "its quality mode (trying constant bitrate next)"
                }
                (RateControl::Quality, _) => {
                    lock(&transient).push((encoder::ffmpeg_name(e.clone()), path));
                    "its quality mode, not as a rejection (trying constant bitrate now, the quality mode again later)"
                }
                (RateControl::Constant, _) => "constant bitrate",
            };
            applog::warn(&format!(
                "encoder {} on the {} path failed in {what}: {reason}",
                encoder::ffmpeg_name(e),
                path.label()
            ));
        }
        result
    });
    let Some(chosen) = chosen else {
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
        "encoder chosen: {} (driver {driver:?}); capture {:?}, audio {:?}",
        chosen.describe(),
        modes.0,
        modes.1
    ));
    let retry_quality = chosen.mode == RateControl::Constant
        && lock(&transient).contains(&(encoder::ffmpeg_name(chosen.encoder.clone()), chosen.path));
    let quality_reprobe: Option<crate::recorder::QualityReprobe> = retry_quality.then(|| {
        let (ffmpeg, cache, key) = (init.ffmpeg.clone(), init.encoder_cache.clone(), key.clone());
        let quality = encoder::Choice { mode: RateControl::Quality, ..chosen.clone() };
        Arc::new(move |cancel: &std::sync::atomic::AtomicBool| match encoder::probe_with_reason_cancellable(
            &ffmpeg,
            quality.encoder.clone(),
            quality.path,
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
                    encoder::ffmpeg_name(quality.encoder.clone())
                ));
                encoder::cache_choice(&cache, &key, &quality);
                true
            }
            Err(reason) => {
                applog::warn(&format!(
                    "{} still fails in its quality mode: {reason}",
                    encoder::ffmpeg_name(quality.encoder.clone())
                ));
                false
            }
        }) as crate::recorder::QualityReprobe
    });
    let remember = {
        let (cache, key, ffmpeg) = (init.encoder_cache.clone(), key.clone(), init.ffmpeg.clone());
        crate::recorder::RememberChoice {
            write: Arc::new(move |choice: &encoder::Choice| {
                if key.is_empty() {
                    applog::info(&format!(
                        "not remembering {}: the graphics driver is unknown, so nothing is cached",
                        choice.describe()
                    ));
                    return;
                }
                // The key of the moment: a driver changed since the choice was made (an
                // update while Overworld runs) makes the step say nothing about the new one.
                let now = encoder::cache_key(&encoder::gpu_driver_version(), &versions);
                if !encoder::cache_choice_if_current(&cache, &key, &now, choice) {
                    applog::info(&format!(
                        "not remembering {}: the graphics driver changed since the step began",
                        choice.describe()
                    ));
                    return;
                }
                applog::info(&format!(
                    "remembered {} for this graphics driver and app version: later starts begin \
                     with it (delete encoder.json in the data folder to test the encoders again)",
                    choice.describe()
                ));
            }),
            probe: Arc::new(move |choice: &encoder::Choice| {
                encoder::probe_with_reason(&ffmpeg, choice.encoder.clone(), choice.path, choice.mode)
            }),
            // Set by the recorder when the user switches FFmpeg.
            retired: Arc::default(),
        }
    };
    let setup = crate::recorder::EncoderSetup {
        ffmpeg: init.ffmpeg.clone(),
        encoder: chosen.encoder,
        rate_control: chosen.mode,
        path: chosen.path,
        quality_reprobe,
        remember: Some(remember),
    };
    Some((setup, modes))
}

impl Engine<Recorder> {
    /// Saves the last `settings.clip_seconds` of the recording: the game it belongs to (for
    /// desktop capture, the game current now or the "Desktop" entry) and the saved clip. Refused as [`Engine::check_can_save`] says; `NotRecording` when
    /// nothing is recorded.
    pub fn save_clip(&self, settings: &Settings, thumbs_dir: Option<&Path>) -> Result<(Game, SavedClip)> {
        self.check_can_save(settings)?;
        let recorder = self.recorder().ok_or(AppError::NotRecording)?;
        let (game, renamed) = self.clip_game(recorder).ok_or(AppError::NotRecording)?;
        let saved = recorder.save_clip_as(settings, thumbs_dir, renamed.then_some(game.name.as_str()))?;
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
