//! Rolling recording through FFmpeg, and saving the last N seconds as a clip.
//!
//! [`Recorder`] is the public API. A recording session runs on its own thread (see
//! `supervisor.rs`); the public methods only send it commands or read a snapshot, so none
//! of them waits on a process while holding the recorder's lock, and a save runs on the
//! caller's thread without pausing the recording.

mod audio_source;
pub mod buffer;
pub(crate) mod child;
pub mod command;
mod folder;
pub mod save;
pub mod supervisor;

#[cfg(test)]
mod tests;

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex, Weak};
use std::thread::JoinHandle;

pub use save::{next_backoff, remix_clip};

use crate::encoder::{Choice, InputPath, RateControl};
use crate::error::{AppError, Result};
use crate::types::{
    AudioMode, AudioSettings, CaptureMode, CaptureTarget, ClipTrack, DesktopStatus, Game,
    RecorderStatus, Settings, VideoEncoder,
};
use audio_source::{AudioBackend, WasapiAudio};
use folder::{delete_in_background, remove_dir_patiently};
use supervisor::{lock, Command, Session, SessionConfig, View};

pub struct RecorderDeps {
    pub ffmpeg: PathBuf,
    pub buffer_root: PathBuf,
    pub encoder: VideoEncoder,
    /// The mode the encoder passed its probe in.
    pub rate_control: RateControl,
    /// The path the encoder passed its probe on.
    pub path: InputPath,
    /// See [`EncoderSetup::remember`].
    pub remember: Option<RememberChoice>,
    pub modes: (CaptureMode, AudioMode),
    /// Set when constant bitrate was chosen only because the quality probe failed for a
    /// reason other than a rejection (a timeout, the session limit): probes the quality mode
    /// again; true if it works now. Run in the background only while nothing records (see
    /// [`Recorder::reprobe_when_idle`]) until it succeeds, after which later sessions use the
    /// quality mode.
    pub quality_reprobe: Option<QualityReprobe>,
}

/// The FFmpeg new sessions, saves and exports run and the encoder chosen with it. Replaced
/// as a whole when the user switches FFmpeg (see [`Recorder::begin_ffmpeg_switch`]).
#[derive(Clone)]
pub struct EncoderSetup {
    pub ffmpeg: PathBuf,
    pub encoder: VideoEncoder,
    pub rate_control: RateControl,
    pub path: InputPath,
    pub quality_reprobe: Option<QualityReprobe>,
    /// Writes a choice to the encoder cache of this FFmpeg and graphics driver: called when a
    /// session stepped to another path (or the CPU encoder) after the chosen one encoded
    /// nothing, and that step has recorded (see `supervisor::persist_step`).
    pub remember: Option<RememberChoice>,
}

/// See [`EncoderSetup::remember`].
#[derive(Clone)]
pub struct RememberChoice {
    /// Writes a choice to the encoder cache. Must return quickly (it writes a small file).
    pub write: Arc<dyn Fn(&Choice) + Send + Sync>,
    /// The capture-independent probe encode of a choice (`encoder::probe_with_reason`):
    /// before a step to the CPU encoder is written, the hardware encoder's own download path
    /// is probed, and the step is written only if that fails too. Blocks up to the probe's
    /// timeout; run off the session thread.
    pub probe: ProbeChoice,
    /// Set once the FFmpeg this choice was made for is no longer the recorder's (the user
    /// switched FFmpeg, see [`Recorder::begin_ffmpeg_switch`]): a step that began before
    /// writes nothing, so it cannot put the old FFmpeg's choice over the new one's cache.
    pub retired: Arc<AtomicBool>,
}

/// See [`RememberChoice::probe`]: `Err` holds the failure reason.
pub type ProbeChoice = Arc<dyn Fn(&Choice) -> std::result::Result<(), String> + Send + Sync>;

/// An encoder and path a session stepped to and proved in this app run.
pub type Stepped = (VideoEncoder, InputPath);

/// Where the encoder choice stands.
enum Setup {
    Ready(EncoderSetup),
    /// The user switched to this FFmpeg; its encoders are being chosen.
    Switching(PathBuf),
    /// No encoder works with this FFmpeg.
    NoEncoder(PathBuf),
}

impl Setup {
    fn ffmpeg(&self) -> &Path {
        match self {
            Setup::Ready(s) => &s.ffmpeg,
            Setup::Switching(p) | Setup::NoEncoder(p) => p,
        }
    }
}

/// Why no recording starts while the encoders of a newly chosen FFmpeg are being chosen.
pub const SWITCHING_MESSAGE: &str =
    "Overworld is checking the encoders of the new FFmpeg. Recording starts in a moment.";
/// Why no recording starts when no encoder works with the newly chosen FFmpeg.
pub const NO_ENCODER_WITH_THIS_FFMPEG: &str =
    "No video encoder works with this FFmpeg. Choose another one in Settings > Recording.";

/// See [`RecorderDeps::quality_reprobe`]. Blocks for up to one probe (about 10 s at most);
/// must give up within a moment once its flag is set (a recording is starting).
pub type QualityReprobe = Arc<dyn Fn(&AtomicBool) -> bool + Send + Sync>;

/// A quality re-probe in progress.
struct ReprobeRun {
    cancel: Arc<AtomicBool>,
    thread: std::thread::JoinHandle<()>,
}

/// What a save gets while a replacing start has ended the old session and the new one is
/// not yet running.
pub const RESTARTING_MESSAGE: &str = "Recording is restarting. Try again in a moment.";

#[derive(Debug, Clone, PartialEq)]
pub struct SavedClip {
    pub path: PathBuf,
    pub thumbnail: Option<PathBuf>,
    pub duration_ms: i64,
    pub size_bytes: i64,
    /// Unix seconds.
    pub created_at: i64,
    /// One per audio source in slot order, all in the mix; empty for a video-only clip.
    pub tracks: Vec<ClipTrack>,
    /// When each step of the save ended (for the save's log line).
    pub times: save::SaveTimes,
}

/// What the video process records.
#[derive(Debug, Clone, PartialEq)]
pub enum RecordSource {
    /// The game's window, or its monitor (per the capture mode).
    Capture,
    /// A real-time `testsrc` pattern (tests only). A hardware encoder fails at once.
    #[cfg(test)]
    Lavfi,
    /// As `Lavfi`, but a hardware encoder records in constant bitrate and fails at once in
    /// its quality mode (tests only).
    #[cfg(test)]
    LavfiQualityRejected,
    /// As `Lavfi`, but a hardware encoder records on the download path and fails at once on
    /// any other (tests only).
    #[cfg(test)]
    LavfiOnlyDownload,
    /// As `Lavfi`, but a hardware encoder records about 1 s of frames, then its run ends
    /// (tests only): a failure after frames, as in a driver reset while recording.
    #[cfg(test)]
    LavfiEndsAfterFrames,
    /// As `Lavfi`, but every run, with any encoder, records about 1 s and then its input
    /// ends: ffmpeg exits with code 0, as when desktop duplication is lost (tests only).
    #[cfg(test)]
    LavfiEndsCleanly,
    /// As `LavfiEndsCleanly` for the first run; every later run's capture cannot open, as
    /// while desktop duplication is unavailable (tests only).
    #[cfg(test)]
    LavfiCaptureLost,
}

pub struct Recorder {
    inner: Arc<Inner>,
}

struct Inner {
    /// The buffer root and capture modes (its FFmpeg and encoder fields are only the
    /// initial [`Inner::setup`]).
    deps: RecorderDeps,
    /// The FFmpeg and encoder new sessions, saves and exports use. Written under `control`.
    setup: Mutex<Setup>,
    source: RecordSource,
    audio: Arc<dyn AudioBackend>,
    on_status: Box<dyn Fn(RecorderStatus) + Send + Sync>,
    /// Held only for quick reads and writes, never while waiting.
    state: Mutex<State>,
    /// Serialises `start` and `stop`, which wait for a session to end.
    control: Mutex<()>,
    /// Held across "decide the status change + call `on_status`" so the listener sees
    /// changes in the order they were decided and never ends on a stale status. Taken
    /// before `state`, never while waiting on a process, a thread or a save.
    notify: Mutex<()>,
    sessions: AtomicU64,
    /// Set by a session that stepped to another path or to the CPU encoder after the chosen
    /// one failed, once that works: later sessions of this app run start with it.
    stepped: Arc<Mutex<Option<Stepped>>>,
    /// Set by a session whose encoder rejected its quality mode and whose constant-bitrate
    /// fallback works: later sessions of this app run start with constant bitrate.
    constant_fallback: Arc<AtomicBool>,
    /// Set once a quality-mode video run has lasted a few seconds in this app run (see
    /// `supervisor::quality_rejected`).
    quality_proven: Arc<AtomicBool>,
    /// The quality re-probe (see [`RecorderDeps::quality_reprobe`]) succeeded.
    quality_restored: Arc<AtomicBool>,
    /// The quality re-probe in progress, if any. Written under `control`.
    reprobe: Mutex<Option<ReprobeRun>>,
    /// One-shot hook that holds the next save open after it selected its segments.
    #[cfg(test)]
    save_gate: Mutex<Option<(Arc<save::SaveGate>, u32)>>,
}

struct State {
    status: RecorderStatus,
    session: Option<SessionHandle>,
    /// A start is replacing a session: saves get [`RESTARTING_MESSAGE`] meanwhile.
    restarting: bool,
}

struct SessionHandle {
    id: u64,
    commands: Sender<Command>,
    view: Arc<Mutex<View>>,
    dir: PathBuf,
    thread: JoinHandle<()>,
}

impl Recorder {
    /// `on_status` is called with every status change. It runs on the session thread (and
    /// on the caller's thread for `start`/`stop`), so it must return quickly, must not block,
    /// and must not call back into this `Recorder` (that would deadlock): hand the status
    /// to another thread or an event loop instead.
    pub fn new(
        deps: RecorderDeps,
        on_status: impl Fn(RecorderStatus) + Send + Sync + 'static,
    ) -> Self {
        Self::with_parts(
            deps,
            RecordSource::Capture,
            Arc::new(WasapiAudio),
            on_status,
        )
    }

    pub(crate) fn with_parts(
        deps: RecorderDeps,
        source: RecordSource,
        audio: Arc<dyn AudioBackend>,
        on_status: impl Fn(RecorderStatus) + Send + Sync + 'static,
    ) -> Self {
        remove_stale_sessions(&deps.buffer_root);
        Recorder {
            inner: Arc::new(Inner {
                setup: Mutex::new(Setup::Ready(EncoderSetup {
                    ffmpeg: deps.ffmpeg.clone(),
                    encoder: deps.encoder.clone(),
                    rate_control: deps.rate_control,
                    path: deps.path,
                    quality_reprobe: deps.quality_reprobe.clone(),
                    remember: deps.remember.clone(),
                })),
                deps,
                source,
                audio,
                on_status: Box::new(on_status),
                state: Mutex::new(State {
                    status: RecorderStatus::Idle,
                    session: None,
                    restarting: false,
                }),
                control: Mutex::new(()),
                notify: Mutex::new(()),
                sessions: AtomicU64::new(0),
                stepped: Arc::new(Mutex::new(None)),
                constant_fallback: Arc::new(AtomicBool::new(false)),
                quality_proven: Arc::new(AtomicBool::new(false)),
                quality_restored: Arc::new(AtomicBool::new(false)),
                reprobe: Mutex::new(None),
                #[cfg(test)]
                save_gate: Mutex::new(None),
            }),
        }
    }

    /// Starts recording `game` (replacing a running session). Audio sources come from
    /// `settings.audio`; if audio cannot start, video is recorded alone. Errors if the
    /// buffer folder cannot be created or the video ffmpeg cannot be started.
    pub fn start(&self, game: Game, target: CaptureTarget, settings: &Settings) -> Result<()> {
        self.start_with_foreground(game, target, settings, true)
    }

    /// [`Recorder::start`], with whether the game is in the foreground: in Monitor capture a
    /// game in the background starts paused (no video process, nothing of the desktop is
    /// recorded) until [`Recorder::set_foreground`] reports it in front.
    pub fn start_with_foreground(
        &self,
        game: Game,
        target: CaptureTarget,
        settings: &Settings,
        game_is_foreground: bool,
    ) -> Result<()> {
        self.replace_session(game, target, settings, game_is_foreground, None)
    }

    /// Starts (or restarts) desktop capture: the screen `target.monitor_index` at native
    /// size with the pointer, system sound (plus the microphone), whatever the capture modes
    /// of this Windows build. The session's game is [`crate::desktop::desktop_game`]; a save
    /// names the game it files the clip under (see [`Recorder::save_clip_as`]).
    pub fn start_desktop(
        &self,
        target: CaptureTarget,
        desktop: DesktopStatus,
        settings: &Settings,
    ) -> Result<()> {
        self.replace_session(crate::desktop::desktop_game(), target, settings, true, Some(desktop))
    }

    fn replace_session(
        &self,
        game: Game,
        target: CaptureTarget,
        settings: &Settings,
        game_is_foreground: bool,
        desktop: Option<DesktopStatus>,
    ) -> Result<()> {
        let inner = &self.inner;
        let _control = lock(&inner.control);
        // The live encoder must not compete with a probe for an encoder session.
        self.cancel_reprobe();
        // Its own statement: the state lock must not be held while the old session ends.
        let old = {
            let mut state = lock(&inner.state);
            state.restarting = state.session.is_some();
            state.session.take()
        };
        if let Some(old) = old {
            end_session(old);
        }
        let result = self.start_session(game, target, settings, game_is_foreground, desktop);
        lock(&inner.state).restarting = false;
        result
    }

    /// The user switched to `ffmpeg` (the app only switches while nothing records): until
    /// [`Recorder::finish_ffmpeg_switch`] no session starts ([`SWITCHING_MESSAGE`]), so the
    /// encoder chosen with the previous FFmpeg never runs against this one.
    pub fn begin_ffmpeg_switch(&self, ffmpeg: &Path) {
        let _control = lock(&self.inner.control);
        self.cancel_reprobe();
        let old = std::mem::replace(&mut *lock(&self.inner.setup), Setup::Switching(ffmpeg.to_path_buf()));
        if let Setup::Ready(EncoderSetup { remember: Some(remember), .. }) = old {
            remember.retired.store(true, Ordering::SeqCst);
        }
    }

    /// The encoders of the new FFmpeg were chosen (`None`: none works with it). What the
    /// previous FFmpeg proved (path steps, CPU and constant-bitrate fallbacks, the quality
    /// re-probe) no longer applies.
    pub fn finish_ffmpeg_switch(&self, chosen: Option<EncoderSetup>) {
        let inner = &self.inner;
        let _control = lock(&inner.control);
        self.cancel_reprobe();
        let mut setup = lock(&inner.setup);
        *setup = match chosen {
            Some(chosen) => Setup::Ready(chosen),
            None => Setup::NoEncoder(setup.ffmpeg().to_path_buf()),
        };
        *lock(&inner.stepped) = None;
        for flag in [&inner.constant_fallback, &inner.quality_proven, &inner.quality_restored] {
            flag.store(false, Ordering::SeqCst);
        }
    }

    /// The `ffmpeg.exe` the next session runs.
    pub fn ffmpeg(&self) -> PathBuf {
        lock(&self.inner.setup).ffmpeg().to_path_buf()
    }

    /// The encoder and rate-control mode the next session would record with (the CPU
    /// after a proven hardware failure). The editor's export encodes with the same (its
    /// frames are in memory, so it needs no path); the CPU at constant bitrate while no
    /// encoder is chosen for the current FFmpeg.
    pub fn encoder_choice(&self) -> (VideoEncoder, RateControl) {
        let Setup::Ready(setup) = &*lock(&self.inner.setup) else {
            return (VideoEncoder::Cpu, RateControl::Constant);
        };
        let (encoder, _) = self.encoder_and_path(setup);
        (encoder, self.rate_control_after(setup.rate_control))
    }

    /// The encoder and path of `setup`, or the step a session proved in this app run.
    fn encoder_and_path(&self, setup: &EncoderSetup) -> Stepped {
        lock(&self.inner.stepped)
            .clone()
            .unwrap_or_else(|| (setup.encoder.clone(), setup.path))
    }

    /// The mode the next session records in (see [`Recorder::rate_control_after`]).
    #[cfg(test)]
    fn next_rate_control(&self) -> RateControl {
        self.encoder_choice().1
    }

    /// Constant bitrate after a proven fallback, the quality mode after a successful
    /// re-probe, else `probed`.
    fn rate_control_after(&self, probed: RateControl) -> RateControl {
        let inner = &self.inner;
        if inner.constant_fallback.load(Ordering::SeqCst) {
            RateControl::Constant
        } else if inner.quality_restored.load(Ordering::SeqCst) {
            RateControl::Quality
        } else {
            probed
        }
    }

    /// Nothing records now (the game has stopped): runs the quality re-probe on a thread of
    /// its own, if one is set, has not yet succeeded, is not already running and no session
    /// exists. A start cancels it first (see [`Recorder::cancel_reprobe`]); its result
    /// applies from the next start.
    pub fn reprobe_when_idle(&self) {
        let inner = &self.inner;
        let _control = lock(&inner.control);
        let reprobe = match &*lock(&inner.setup) {
            Setup::Ready(EncoderSetup { quality_reprobe: Some(reprobe), .. }) => reprobe.clone(),
            _ => return,
        };
        // After a step the probed encoder and path no longer apply (and a re-probe that
        // works would write them back to the cache over the step).
        if inner.quality_restored.load(Ordering::SeqCst)
            || lock(&inner.stepped).is_some()
            || lock(&inner.state).session.is_some()
        {
            return;
        }
        let mut slot = lock(&inner.reprobe);
        if slot.as_ref().is_some_and(|run| !run.thread.is_finished()) {
            return;
        }
        let cancel = Arc::new(AtomicBool::new(false));
        let (restored, flag) = (inner.quality_restored.clone(), cancel.clone());
        let spawned = std::thread::Builder::new()
            .name("overworld-quality-probe".into())
            .spawn(move || {
                let works = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| reprobe(&flag)))
                    .unwrap_or(false);
                // A cancelled probe proves nothing, whatever it answered.
                if works && !flag.load(Ordering::SeqCst) {
                    restored.store(true, Ordering::SeqCst);
                }
            });
        *slot = spawned.ok().map(|thread| ReprobeRun { cancel, thread });
    }

    /// Cancels a running quality re-probe and waits for it to end (its ffmpeg is killed
    /// within one poll, about 50 ms). Called under `control` before a start, so a live encoder
    /// never opens while a probe holds an encoder session; and by `stop`.
    fn cancel_reprobe(&self) {
        let run = lock(&self.inner.reprobe).take();
        if let Some(run) = run {
            run.cancel.store(true, Ordering::SeqCst);
            let _ = run.thread.join();
        }
    }

    fn start_session(
        &self,
        game: Game,
        target: CaptureTarget,
        settings: &Settings,
        game_is_foreground: bool,
        desktop: Option<DesktopStatus>,
    ) -> Result<()> {
        let inner = &self.inner;
        let ready = match &*lock(&inner.setup) {
            Setup::Ready(setup) => Ok(setup.clone()),
            Setup::Switching(_) => Err(SWITCHING_MESSAGE),
            Setup::NoEncoder(_) => Err(NO_ENCODER_WITH_THIS_FFMPEG),
        };
        let setup = match ready {
            Ok(setup) => setup,
            Err(message) => {
                self.set_status(RecorderStatus::Idle);
                return Err(AppError::RecordingOff(message.into()));
            }
        };
        let id = inner.sessions.fetch_add(1, Ordering::SeqCst) + 1;
        let dir = inner
            .deps
            .buffer_root
            .join(format!("session-{}-{id}", std::process::id()));
        let (tx, rx) = std::sync::mpsc::channel();
        let (encoder, path) = self.encoder_and_path(&setup);
        let rate_control = self.rate_control_after(setup.rate_control);
        let (capture_mode, audio_mode) = if desktop.is_some() {
            (CaptureMode::Monitor, AudioMode::System)
        } else {
            inner.deps.modes.clone()
        };
        let cfg = SessionConfig {
            ffmpeg: setup.ffmpeg.clone(),
            encoder,
            capture_mode,
            audio_mode,
            source: inner.source.clone(),
            audio: inner.audio.clone(),
            game,
            target,
            settings: settings.clone(),
            dir: dir.clone(),
            path,
            stepped: inner.stepped.clone(),
            remember: setup.remember.clone(),
            rate_control,
            constant_fallback: inner.constant_fallback.clone(),
            quality_proven: inner.quality_proven.clone(),
            start_in_background: !game_is_foreground,
            desktop,
        };
        let started = Session::start(cfg, tx.clone()).and_then(|(session, view)| {
            let status = session.status();
            let sink = StatusSink {
                inner: Arc::downgrade(inner),
                id,
            };
            let thread = std::thread::Builder::new()
                .name("overworld-recorder".into())
                .spawn(move || run_session(session, rx, &sink))?;
            Ok((
                SessionHandle {
                    id,
                    commands: tx,
                    view,
                    dir: dir.clone(),
                    thread,
                },
                status,
            ))
        });
        let (handle, status) = match started {
            Ok(started) => started,
            Err(err) => {
                remove_dir_patiently(&dir);
                self.set_status(RecorderStatus::Idle);
                return Err(err);
            }
        };
        // Installed together with its starting status, under one lock: the session thread
        // can only publish once its id is current, so a newer status is never overwritten.
        let _notify = lock(&inner.notify);
        let changed = {
            let mut state = lock(&inner.state);
            state.session = Some(handle);
            state.restarting = false;
            let changed = state.status != status;
            state.status = status.clone();
            changed
        };
        if changed {
            (inner.on_status)(status);
        }
        Ok(())
    }

    /// Applies new audio settings; a change of sources restarts recording with a cleared
    /// buffer. No-op when not recording.
    pub fn update_audio(&self, audio: AudioSettings) {
        self.send(Command::UpdateAudio(audio));
    }

    /// Records another window (or the same window at a new size), keeping the buffer.
    /// No-op when not recording.
    pub fn retarget(&self, target: CaptureTarget) -> Result<()> {
        self.send(Command::Retarget(target));
        Ok(())
    }

    /// Monitor mode only: pauses video while the game is in the background.
    pub fn set_foreground(&self, game_is_foreground: bool) {
        self.send(Command::Foreground(game_is_foreground));
    }

    /// Stops both ffmpeg processes and the audio capture at once and deletes the buffer;
    /// if a save is still reading the buffer, the last such save deletes it when it ends.
    pub fn stop(&self) {
        let _control = lock(&self.inner.control);
        self.cancel_reprobe();
        let session = lock(&self.inner.state).session.take();
        if let Some(session) = session {
            end_session(session);
        }
        self.set_status(RecorderStatus::Idle);
    }

    /// Saves the last `settings.clip_seconds` to
    /// `<clips_dir>\<game>\<game> YYYY-MM-DD HH-mm-ss.mp4` with a thumbnail in `thumbs_dir`.
    /// `NotRecording` when idle; `ClipsDirUnavailable` when the folder cannot be created or
    /// written (recording continues either way); `RecordingOff` when the session has failed
    /// and its newest footage is older than `save::STALE_AFTER`. A save that has begun completes even if
    /// the recording is stopped or replaced meanwhile. What housekeeping keeps is set by
    /// `start` and [`Recorder::set_clip_seconds`], not by this call.
    pub fn save_clip(&self, settings: &Settings, thumbs_dir: &Path) -> Result<SavedClip> {
        self.save_clip_as(settings, Some(thumbs_dir), None)
    }

    /// [`Recorder::save_clip`], filed under `game_name` (its folder and file name) instead
    /// of the session's game when given: desktop capture files a clip under the game
    /// detected at the moment of the save. Without `thumbs_dir` no thumbnail is made (the
    /// app makes it after the clip is in the library and its feedback is out).
    pub fn save_clip_as(
        &self,
        settings: &Settings,
        thumbs_dir: Option<&Path>,
        game_name: Option<&str>,
    ) -> Result<SavedClip> {
        let view = {
            let state = lock(&self.inner.state);
            state
                .session
                .as_ref()
                .map(|s| s.view.clone())
                .ok_or_else(|| no_session_error(state.restarting))?
        };
        // A failed session keeps its buffer but records nothing new (see `save::check_fresh`);
        // nor does one whose capture has been down for the stale age (it keeps trying).
        let failed = match self.status() {
            RecorderStatus::Failed { message } => Some(message),
            _ => None,
        };
        let down_since = lock(&view).video_down_since;
        let stopped = match (&failed, down_since) {
            (Some(message), _) => Some(save::Halt::Stopped(message)),
            (None, Some(_)) => Some(save::Halt::Interrupted),
            (None, None) => None,
        };
        let (buffer, labels, session_game) = register_save(&view)?;
        let _guard = SaveGuard(&view);
        let game_name = game_name.map_or(session_game, str::to_string);
        #[cfg(test)]
        let gate = self.take_save_gate();
        let ffmpeg = self.ffmpeg();
        save::save(&save::SaveRequest {
            ffmpeg: &ffmpeg,
            buffer: &buffer,
            labels: &labels,
            game_name: &game_name,
            clips_dir: settings.clips_dir.as_deref(),
            clip_seconds: settings.clip_seconds,
            thumbs_dir,
            stopped,
            #[cfg(test)]
            gate,
        })
    }

    /// The test gate for this save, if armed (its own statement: the slot's lock must not
    /// live on through the save).
    #[cfg(test)]
    fn take_save_gate(&self) -> Option<Arc<save::SaveGate>> {
        let mut slot = lock(&self.inner.save_gate);
        let (gate, uses) = slot.as_mut()?;
        let gate = gate.clone();
        *uses -= 1;
        if *uses == 0 {
            *slot = None;
        }
        Some(gate)
    }

    /// Passes the next `saves` saves through `gate` once each has chosen its segments.
    #[cfg(test)]
    pub(crate) fn gate_next_saves(&self, gate: Arc<save::SaveGate>, saves: u32) {
        *lock(&self.inner.save_gate) = (saves > 0).then_some((gate, saves));
    }

    /// Removes an armed test gate that no save took.
    #[cfg(test)]
    pub(crate) fn disarm_save_gate(&self) {
        *lock(&self.inner.save_gate) = None;
    }

    /// Sets the clip length the rolling buffer keeps (it keeps `seconds + 5`), from now on:
    /// lowering it lets the next housekeeping trim, raising it keeps more from now on.
    /// No-op when not recording; `start` takes it from its settings.
    pub fn set_clip_seconds(&self, seconds: u32) {
        let view = lock(&self.inner.state)
            .session
            .as_ref()
            .map(|s| s.view.clone());
        if let Some(view) = view {
            lock(&view).keep_seconds = seconds;
        }
    }

    /// Makes the session behave as if window capture had failed twice (tests only).
    #[cfg(test)]
    pub(crate) fn force_monitor_fallback(&self) {
        self.send(Command::FallBackToMonitor);
    }

    pub fn status(&self) -> RecorderStatus {
        lock(&self.inner.state).status.clone()
    }

    fn send(&self, command: Command) {
        if let Some(session) = &lock(&self.inner.state).session {
            let _ = session.commands.send(command);
        }
    }

    fn set_status(&self, status: RecorderStatus) {
        let _notify = lock(&self.inner.notify);
        let changed = {
            let mut state = lock(&self.inner.state);
            let changed = state.status != status;
            state.status = status.clone();
            changed
        };
        if changed {
            (self.inner.on_status)(status);
        }
    }

    /// Whether a session of this recorder fell back to constant bitrate and proved it.
    #[cfg(test)]
    pub(crate) fn uses_constant_fallback(&self) -> bool {
        self.inner.constant_fallback.load(Ordering::SeqCst)
    }

    /// `(video, audio)` ffmpeg process ids of the running session.
    #[cfg(test)]
    pub(crate) fn pids(&self) -> (Option<u32>, Option<u32>) {
        let Some(view) = lock(&self.inner.state)
            .session
            .as_ref()
            .map(|s| s.view.clone())
        else {
            return (None, None);
        };
        let view = lock(&view);
        (view.video_pid, view.audio_pid)
    }

    #[cfg(test)]
    pub(crate) fn buffer_dir(&self) -> Option<PathBuf> {
        let view = lock(&self.inner.state)
            .session
            .as_ref()
            .map(|s| s.view.clone())?;
        let dir = lock(&view).buffer.clone();
        Some(dir)
    }
}

impl Drop for Recorder {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Why a save finds no session: a replacing start in progress, or nothing being recorded.
fn no_session_error(restarting: bool) -> AppError {
    if restarting {
        AppError::RecordingOff(RESTARTING_MESSAGE.into())
    } else {
        AppError::NotRecording
    }
}

/// Publishes a session's status unless that session has since been replaced or stopped.
struct StatusSink {
    inner: Weak<Inner>,
    id: u64,
}

impl StatusSink {
    fn publish(&self, status: RecorderStatus) {
        let Some(inner) = self.inner.upgrade() else {
            return;
        };
        let _notify = lock(&inner.notify);
        let changed = {
            let mut state = lock(&inner.state);
            let current = state.session.as_ref().is_some_and(|s| s.id == self.id);
            let changed = current && state.status != status;
            if changed {
                state.status = status.clone();
            }
            changed
        };
        if changed {
            (inner.on_status)(status);
        }
    }
}

fn run_session(session: Session, commands: std::sync::mpsc::Receiver<Command>, sink: &StatusSink) {
    let publish = |status| sink.publish(status);
    // A panic drops the session while unwinding, which stops its processes.
    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        session.run(commands, &publish)
    }));
    if outcome.is_err() {
        sink.publish(RecorderStatus::Failed {
            message: "the recorder stopped unexpectedly".into(),
        });
    }
}

/// Stops a session's thread (which stops its processes) and deletes its buffer, or hands
/// the deletion to the last save still reading it.
fn end_session(session: SessionHandle) {
    let _ = session.commands.send(Command::Stop);
    let _ = session.thread.join();
    release_buffer(&session.view, session.dir);
}

/// Claims the buffer for a save: `(buffer, labels, game name)`, or `NotRecording` once the
/// session has ended (its buffer may already be gone or promised to another save).
fn register_save(view: &Mutex<View>) -> Result<(PathBuf, Vec<String>, String)> {
    let mut v = lock(view);
    if v.ended {
        return Err(AppError::NotRecording);
    }
    v.saves += 1;
    Ok((v.buffer.clone(), v.labels.clone(), v.game.name.clone()))
}

/// Marks the session ended (no new save can begin) and deletes `dir` now if no save is
/// running; otherwise the last [`SaveGuard`] deletes it.
fn release_buffer(view: &Mutex<View>, dir: PathBuf) {
    {
        let mut view = lock(view);
        view.ended = true;
        if view.saves > 0 {
            view.delete_when_saved = Some(dir);
            return;
        }
    }
    remove_dir_patiently(&dir);
}

/// Deletes session folders left behind by an earlier run of the app (e.g. after a crash).
fn remove_stale_sessions(buffer_root: &Path) {
    for entry in std::fs::read_dir(buffer_root)
        .into_iter()
        .flatten()
        .flatten()
    {
        if entry.file_name().to_string_lossy().starts_with("session-") {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
}

/// Ends a save's claim on the buffer; the last save of an ended session deletes it.
struct SaveGuard<'a>(&'a Mutex<View>);

impl Drop for SaveGuard<'_> {
    fn drop(&mut self) {
        let orphaned = {
            let mut view = lock(self.0);
            view.saves = view.saves.saturating_sub(1);
            if view.saves == 0 {
                view.delete_when_saved.take()
            } else {
                None
            }
        };
        // On a short-lived thread, so the save returns as soon as its clip is written
        // (startup cleanup of stale session folders is the backstop).
        delete_in_background(orphaned.into_iter().collect());
    }
}
