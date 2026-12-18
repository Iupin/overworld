//! One recording session: the video and audio ffmpeg processes, the audio capture feeding
//! the audio process, and the rolling buffer they write, all owned by one session thread.
//!
//! Rules (research "Decisions for Tasks 4-6, 17"): both processes share the session's epoch
//! E. Only the video process is restarted for a retarget, a window size change, a
//! foreground pause/resume (Monitor mode) or a video crash; it keeps E and the buffer and
//! continues the segment numbering. If the audio process or capture fails, or the audio
//! slot layout changes, both stop, the buffer is cleared, and both start again with a new E
//! (in a new folder). The thread never holds a lock while it waits on a process.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use super::audio_source::{AudioBackend, AudioHandle};
use super::child::FfmpegChild;
use super::command::{audio_args, video_args, AudioSpec, VideoSpec};
use super::folder::{
    audio_segments, delete_in_background, next_number, read_list, trim_victims, video_list_name,
    video_lists, video_segments, AUDIO_LIST,
};
use super::save::{next_backoff, STALE_AFTER};
use super::{RecordSource, RememberChoice, Stepped};
use crate::audio::{self, slot_labels, SourceReport};
use crate::encoder::{
    ffmpeg_name, has_quality_mode, is_encoder_rejection, is_transient_failure, next_step, Choice,
    InputPath, ProbeResult, RateControl,
};
use crate::error::{AppError, Result};
use crate::types::{
    AudioMode, AudioSettings, CaptureMode, CaptureTarget, DesktopStatus, Game, RecorderStatus,
    Settings, VideoEncoder,
};

/// A window-capture run that exits sooner than this counts as an early exit; two in a row
/// switch the session to Monitor capture.
const EARLY_EXIT: Duration = Duration::from_secs(3);
const EARLY_EXITS_FOR_FALLBACK: u32 = 2;
/// A video run that lasts this long after a fallback (to constant bitrate after the quality
/// mode was rejected) proves it: the recorder then keeps that fallback for the rest of the app
/// run. A step to another path or encoder must also have closed a segment (see
/// [`Session::step_recorded`]).
const FALLBACK_PROVEN: Duration = Duration::from_secs(3);
/// A hardware-encoder video run that ends sooner than this having encoded nothing failed in
/// the encoder or its input path, not in the capture (see [`pipeline_failed`]).
const PIPELINE_FAILURE_WINDOW: Duration = Duration::from_secs(5);
/// Such failures in a row (same encoder and path) before the next path is tried.
const PIPELINE_FAILURES_FOR_STEP: u32 = 2;
/// The wait before the same path is tried again after one such failure.
const PIPELINE_RETRY: Duration = Duration::from_secs(1);
/// A process that ran this long has its restart backoff reset.
const STABLE_RUN: Duration = Duration::from_secs(30);
/// Segments kept beyond the clip length.
const KEEP_EXTRA_SECONDS: u32 = 5;
/// Housekeeping runs at least this often, and also as soon as a segment list grows (so a
/// closed segment never waits a whole tick to push an old one out).
const HOUSEKEEPING_INTERVAL: Duration = Duration::from_secs(1);
const LOOP_POLL: Duration = Duration::from_millis(100);
/// Most current-epoch files deleted per housekeeping round (under the `View` lock); a
/// larger backlog (e.g. after lowering the clip length) is worked off over later rounds.
pub(crate) const DELETES_PER_ROUND: usize = 16;

// ---- video restarts ----

/// What to do after the video process exited on its own.
#[derive(Debug, PartialEq)]
enum AfterExit {
    FallBackToMonitor,
    RetryIn(Duration),
    GiveUp,
}

/// Counts video exits for the restart backoff and the window-capture fallback.
#[derive(Debug, Default, PartialEq)]
struct VideoRestarts {
    /// Window-capture runs in a row that ended within [`EARLY_EXIT`].
    early_exits: u32,
    /// Restarts since the last stable run after failures that may be the encoder's.
    attempts: u32,
    /// Restarts since the last stable run after the capture ended or failed (see
    /// [`capture_ended`]); these never give up.
    capture_attempts: u32,
}

/// The longest wait between two tries of a capture that keeps ending: a failing try is cheap
/// (ffmpeg exits within about half a second), and a longer wait would lose the first seconds
/// after the outage (the lock screen closed, the UAC prompt answered).
const CAPTURE_RETRY_MAX: Duration = Duration::from_secs(5);

impl VideoRestarts {
    /// A run that lasted `age` exited. Window capture that exits early twice in a row falls
    /// back to Monitor capture (counters reset); otherwise retry after the backoff.
    fn on_exit(&mut self, window_capture: bool, age: Duration) -> AfterExit {
        if let Some(fallback) = self.after_run(window_capture, age) {
            return fallback;
        }
        self.retry()
    }

    /// A run that lasted `age` ended because its capture did ([`capture_ended`]): the same
    /// window-to-monitor fallback, otherwise a retry after 1, 2, 4 s, then every
    /// [`CAPTURE_RETRY_MAX`], for as long as the session lives. Such endings (a lost desktop
    /// duplication, a window that closed) pass, and are not the encoder's: they never give
    /// up, and they leave the encoder's own retries ([`VideoRestarts::attempts`]) alone.
    fn on_capture_end(&mut self, window_capture: bool, age: Duration) -> AfterExit {
        if let Some(fallback) = self.after_run(window_capture, age) {
            return fallback;
        }
        let delay = capture_retry_delay(self.capture_attempts);
        self.capture_attempts = self.capture_attempts.saturating_add(1);
        AfterExit::RetryIn(delay)
    }

    /// What every exit counts: a stable run resets the backoffs; two early window-capture
    /// exits in a row fall back to Monitor capture (`Some`, counters reset).
    fn after_run(&mut self, window_capture: bool, age: Duration) -> Option<AfterExit> {
        if age >= STABLE_RUN {
            self.attempts = 0;
            self.capture_attempts = 0;
        }
        if age >= EARLY_EXIT || !window_capture {
            self.early_exits = 0;
        } else {
            self.early_exits += 1;
            if self.early_exits >= EARLY_EXITS_FOR_FALLBACK {
                *self = VideoRestarts::default();
                return Some(AfterExit::FallBackToMonitor);
            }
        }
        None
    }

    /// The next backoff step, or `GiveUp` after the last.
    fn retry(&mut self) -> AfterExit {
        match next_backoff(self.attempts) {
            Some(delay) => {
                self.attempts += 1;
                AfterExit::RetryIn(delay)
            }
            None => AfterExit::GiveUp,
        }
    }
}

/// The wait before capture retry number `attempts` (from 0): 1, 2, 4 s, then
/// [`CAPTURE_RETRY_MAX`].
fn capture_retry_delay(attempts: u32) -> Duration {
    Duration::from_secs(1u64 << attempts.min(3)).min(CAPTURE_RETRY_MAX)
}

/// Capture endings of one outage logged in full; after these, at most one line per
/// [`CAPTURE_LOG_EVERY`] (see [`log_capture_end`]).
const CAPTURE_LOGGED_TRIES: u32 = 5;
const CAPTURE_LOG_EVERY: Duration = Duration::from_secs(30);

/// Whether try number `tries` (from 1) of an outage is logged: the first
/// [`CAPTURE_LOGGED_TRIES`], then one when [`CAPTURE_LOG_EVERY`] has passed since the last
/// logged one (`last_logged`).
fn log_capture_end(tries: u32, last_logged: Option<Instant>, now: Instant) -> bool {
    tries <= CAPTURE_LOGGED_TRIES
        || last_logged.is_none_or(|at| now.saturating_duration_since(at) >= CAPTURE_LOG_EVERY)
}

/// Whether video counts as interrupted (shown in the status, saves of old footage refused):
/// it has been down since `down_since` ([`Session::video_down_since`]) for at least
/// [`STALE_AFTER`], the age at which a save refuses footage as not new.
fn interrupted(down_since: Option<Instant>, now: Instant) -> bool {
    down_since.is_some_and(|at| now.saturating_duration_since(at) >= STALE_AFTER)
}

/// What a "Recording stopped" notification and the status say when video gave up; the
/// details (ffmpeg's last lines) are in the log, not in front of the user.
pub(crate) const VIDEO_FAILED_MESSAGE: &str =
    "video capture keeps failing. Overworld tries again by itself; the log has the details";

// ---- what saves and the public API see ----

/// The session's state shared with saves; locked only briefly.
pub(crate) struct View {
    pub game: Game,
    /// The folder of the current epoch.
    pub buffer: PathBuf,
    /// Slot labels of the running audio; empty while recording video only.
    pub labels: Vec<String>,
    /// The clip length housekeeping keeps (plus [`KEEP_EXTRA_SECONDS`]).
    pub keep_seconds: u32,
    /// Saves in progress; housekeeping deletes nothing while there are any.
    pub saves: u32,
    pub video_pid: Option<u32>,
    pub audio_pid: Option<u32>,
    /// The session has ended: no new save may begin.
    pub ended: bool,
    /// Video has been down since then after its capture ended (see
    /// `Session::video_down_since`): a save refuses footage older than `STALE_AFTER`.
    pub video_down_since: Option<Instant>,
    /// The session folder, left for the last running save to delete.
    pub delete_when_saved: Option<PathBuf>,
    /// Audio gave up for this session after its restarts failed (tests only).
    #[cfg(test)]
    pub audio_gave_up: bool,
}

pub(crate) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

pub(crate) enum Command {
    Retarget(CaptureTarget),
    Foreground(bool),
    UpdateAudio(AudioSettings),
    /// A report from audio run `.0`.
    Report(u64, SourceReport),
    /// As if window capture had exited early twice (tests only).
    #[cfg(test)]
    FallBackToMonitor,
    Stop,
}

/// Everything a session is started with.
pub(crate) struct SessionConfig {
    pub ffmpeg: PathBuf,
    pub encoder: VideoEncoder,
    pub capture_mode: CaptureMode,
    pub audio_mode: AudioMode,
    pub source: RecordSource,
    pub audio: Arc<dyn AudioBackend>,
    pub game: Game,
    pub target: CaptureTarget,
    pub settings: Settings,
    /// The session's folder; each epoch gets a folder inside it.
    pub dir: PathBuf,
    /// How the capture's frames reach the encoder.
    pub path: InputPath,
    /// Shared with the recorder: set once a session has stepped to another path or to the
    /// CPU encoder and that works, so later sessions of this app run start with it (see
    /// [`Session::step_down`] and [`Session::fall_back_to_cpu`]).
    pub stepped: Arc<Mutex<Option<Stepped>>>,
    /// Writes a step that proved itself after zero-frame failures to the encoder cache, so
    /// later app starts begin with it (see [`persist_step`]).
    pub remember: Option<RememberChoice>,
    /// How the hardware encoder controls the bitrate in this session.
    pub rate_control: RateControl,
    /// Shared with the recorder: set once a session's encoder rejected its quality mode and
    /// constant bitrate works, so later sessions of this app run start with constant
    /// bitrate (see [`Session::fall_back_to_constant_bitrate`]). Never written to the
    /// encoder cache.
    pub constant_fallback: Arc<AtomicBool>,
    /// Shared with the recorder: set once a quality-mode video run has lasted
    /// [`FALLBACK_PROVEN`] in this app run. After that no exit counts as a rejection of the
    /// quality mode (see [`quality_rejected`]).
    pub quality_proven: Arc<AtomicBool>,
    /// Start with video paused (Monitor capture only): the game is not in the foreground.
    pub start_in_background: bool,
    /// Set for desktop capture: a whole screen in Monitor mode with system audio and the
    /// pointer, never paused for a game in the background; reported in `Buffering`.
    pub desktop: Option<DesktopStatus>,
}

struct VideoRun {
    child: FfmpegChild,
    /// This run's segment list: a line per closed segment.
    list: PathBuf,
}

struct AudioRun {
    id: u64,
    child: FfmpegChild,
    /// Declared after `child`: dropped (pipe closed) after ffmpeg has stopped.
    capture: Box<dyn AudioHandle>,
}

/// Unique audio run ids, also used to make pipe names unique.
static AUDIO_RUNS: AtomicU64 = AtomicU64::new(1);

pub(crate) struct Session {
    cfg: SessionConfig,
    view: Arc<Mutex<View>>,
    commands: Sender<Command>,
    /// The capture mode in use (Monitor after a window-capture fallback).
    mode: CaptureMode,
    video_restarts: VideoRestarts,
    epoch: u64,
    dir: PathBuf,
    video: Option<VideoRun>,
    video_restart_at: Option<Instant>,
    audio: Option<AudioRun>,
    audio_start_at: Option<Instant>,
    audio_attempts: u32,
    audio_started: Instant,
    report: SourceReport,
    paused: bool,
    failed: Option<String>,
    /// Folders of earlier epochs, deleted when no save is using them.
    graveyard: Vec<PathBuf>,
    last_housekeeping: Instant,
    /// Total size of the segment lists at the last housekeeping.
    lists_size: u64,
    /// Slot labels of the audio segments in the current epoch (`None`: none recorded).
    epoch_audio_layout: Option<Vec<String>>,
    /// The session switched to another path or to the CPU encoder, and that has not yet
    /// recorded (see [`Session::step_recorded`]).
    step_trial: Option<StepTrial>,
    /// Video runs in a row that failed in the encoder or its path (see [`pipeline_failed`]).
    pipeline_failures: u32,
    /// The rate control the session began with: a step to another path records in it again
    /// (see [`step_mode`]).
    start_mode: RateControl,
    /// The session stepped to another path after runs that encoded nothing: from then on an
    /// encoder-open error is the path's failure, not a rejection of the quality mode.
    stepping: bool,
    /// The session switched to constant bitrate after the quality mode was rejected, and
    /// the constant-bitrate run has not yet lasted [`FALLBACK_PROVEN`].
    constant_trial: bool,
    /// Video has been down since then: a run ended because of its capture ([`capture_ended`])
    /// and no run has closed a segment since. Mirrored in [`View::video_down_since`].
    video_down_since: Option<Instant>,
    /// Capture endings since video went down (for the log).
    outage_tries: u32,
    /// When a capture ending of this outage was last logged (see [`log_capture_end`]).
    outage_logged_at: Option<Instant>,
    /// Video runs started in this session.
    video_runs: u32,
}

impl Session {
    /// Creates the folders and starts audio (video-only if it cannot start) and video.
    /// Errors if the buffer folder cannot be made or the video process cannot start.
    pub(crate) fn start(
        cfg: SessionConfig,
        commands: Sender<Command>,
    ) -> Result<(Session, Arc<Mutex<View>>)> {
        let epoch = unix_seconds();
        let dir = cfg.dir.join(epoch.to_string());
        std::fs::create_dir_all(&dir)?;
        let view = Arc::new(Mutex::new(View {
            game: cfg.game.clone(),
            buffer: dir.clone(),
            labels: Vec::new(),
            keep_seconds: cfg.settings.clip_seconds,
            saves: 0,
            video_pid: None,
            audio_pid: None,
            ended: false,
            video_down_since: None,
            delete_when_saved: None,
            #[cfg(test)]
            audio_gave_up: false,
        }));
        let paused = cfg.start_in_background
            && cfg.capture_mode == CaptureMode::Monitor
            && cfg.desktop.is_none();
        let mut session = Session {
            mode: cfg.capture_mode.clone(),
            start_mode: cfg.rate_control,
            video_down_since: None,
            outage_tries: 0,
            outage_logged_at: None,
            video_runs: 0,
            stepping: false,
            cfg,
            view: view.clone(),
            commands,
            video_restarts: VideoRestarts::default(),
            epoch,
            dir,
            video: None,
            video_restart_at: None,
            audio: None,
            audio_start_at: None,
            audio_attempts: 0,
            audio_started: Instant::now(),
            report: SourceReport::default(),
            paused,
            failed: None,
            graveyard: Vec::new(),
            last_housekeeping: Instant::now(),
            lists_size: 0,
            epoch_audio_layout: None,
            step_trial: None,
            pipeline_failures: 0,
            constant_trial: false,
        };
        // Audio first: its pipe must exist before its ffmpeg starts.
        if let Err(e) = session.start_audio() {
            crate::applog::warn(&format!("audio could not start; recording video only: {e}"));
        }
        session.start_video()?;
        Ok((session, view))
    }

    /// Runs until `Stop` or until every sender is gone, publishing status changes. Every
    /// process and the capture are stopped when the session is dropped.
    pub(crate) fn run(mut self, commands: Receiver<Command>, publish: &dyn Fn(RecorderStatus)) {
        loop {
            match commands.recv_timeout(LOOP_POLL) {
                Ok(Command::Stop) | Err(RecvTimeoutError::Disconnected) => break,
                Ok(command) => self.handle(command),
                Err(RecvTimeoutError::Timeout) => {}
            }
            self.poll();
            publish(self.status());
        }
    }

    pub(crate) fn status(&self) -> RecorderStatus {
        let game = self.cfg.game.clone();
        if let Some(message) = &self.failed {
            RecorderStatus::Failed {
                message: message.clone(),
            }
        } else if self.paused {
            RecorderStatus::Paused { game }
        } else {
            RecorderStatus::Buffering {
                game,
                encoder: self.cfg.encoder.clone(),
                audio: self.audio.is_some() && self.report.any_audio,
                mic_live: self.audio.is_some() && self.report.mic_live,
                missing_audio: if self.audio.is_some() {
                    self.report.missing.clone()
                } else {
                    Vec::new()
                },
                muted_audio: if self.audio.is_some() {
                    self.report.muted.clone()
                } else {
                    Vec::new()
                },
                desktop: self.cfg.desktop.clone(),
                interrupted: interrupted(self.video_down_since, Instant::now()),
            }
        }
    }

    fn handle(&mut self, command: Command) {
        match command {
            Command::Retarget(target) => self.retarget(target),
            Command::Foreground(foreground) => self.set_foreground(foreground),
            Command::UpdateAudio(settings) => self.update_audio(settings),
            Command::Report(id, report) => {
                if self.audio.as_ref().is_some_and(|run| run.id == id) {
                    self.report = report;
                }
            }
            #[cfg(test)]
            Command::FallBackToMonitor => {
                self.stop_video();
                self.after_video_exit(AfterExit::FallBackToMonitor, "test");
            }
            Command::Stop => {}
        }
    }

    /// Records `target` from now on. Only video restarts (keeping E and the buffer), except:
    /// - after `Failed`, everything starts over in a new epoch;
    /// - in `Process` audio mode a new game process id restarts audio too, clearing the
    ///   buffer: the capture follows the game's process tree, and a restarted audio stream
    ///   cannot be joined to the old one (accepted by the architect). `System` audio does not
    ///   depend on the game's pid, so it keeps running.
    ///
    /// A new window gets window capture again after a Window-to-Monitor fallback, which
    /// also ends a background pause (pausing exists only in Monitor mode).
    fn retarget(&mut self, target: CaptureTarget) {
        if target == self.cfg.target && self.failed.is_none() {
            return;
        }
        let new_process = target.pid != self.cfg.target.pid;
        self.cfg.target = target;
        self.mode = self.cfg.capture_mode.clone();
        if self.mode != CaptureMode::Monitor {
            self.paused = false;
        }
        self.video_restarts = VideoRestarts::default();
        self.video_restart_at = None;
        self.pipeline_failures = 0;
        // A new target may explain an early exit: a constant-bitrate run from now on proves
        // nothing about the quality mode.
        self.constant_trial = false;
        let audio_follows_pid = new_process && self.cfg.audio_mode == AudioMode::Process;
        if audio_follows_pid || self.failed.is_some() {
            self.failed = None;
            self.audio_attempts = 0;
            self.restart_all(Duration::ZERO);
        } else {
            self.stop_video();
            self.start_video_or_retry();
        }
    }

    fn set_foreground(&mut self, foreground: bool) {
        // Desktop capture records the screen whatever is in front.
        if self.mode != CaptureMode::Monitor || self.failed.is_some() || self.cfg.desktop.is_some() {
            return;
        }
        if !foreground && !self.paused {
            self.paused = true;
            self.stop_video();
            self.video_restart_at = None;
            // Paused on purpose: nothing is interrupted.
            self.end_outage(false);
        } else if foreground && self.paused {
            self.paused = false;
            self.video_restarts.attempts = 0;
            self.start_video_or_retry();
        }
    }

    /// Applies new audio settings. A running capture takes them in place unless the slot
    /// layout changes, which restarts both processes in a new epoch (clearing the buffer
    /// once). With no audio running, a pending start uses the new settings, and otherwise
    /// (never started, or given up) audio is started now: in the current epoch if its audio
    /// segments have the same layout (or there are none), else in a new epoch (see
    /// [`Session::begin_audio`]).
    fn update_audio(&mut self, settings: AudioSettings) {
        self.cfg.settings.audio = settings.clone();
        if self.failed.is_some() {
            return;
        }
        match &self.audio {
            Some(run) if run.capture.update(settings) => {}
            Some(_) => {
                self.audio_attempts = 0;
                self.restart_all(Duration::ZERO);
            }
            None if self.audio_start_at.is_some() => {}
            None => {
                self.audio_attempts = 0;
                self.begin_audio();
            }
        }
    }

    /// Starts audio with the current settings when none is running. If the current epoch
    /// already holds audio segments in another slot layout, one `audio.csv` would mix
    /// stream counts, so this goes through the clear-and-new-epoch path instead (once:
    /// the new epoch has no audio segments). A failed start is retried after the backoff.
    fn begin_audio(&mut self) {
        let wanted = slot_labels(self.cfg.audio_mode.clone(), &self.cfg.settings.audio);
        if self
            .epoch_audio_layout
            .as_ref()
            .is_some_and(|layout| *layout != wanted)
        {
            self.restart_all(Duration::ZERO);
        } else if let Err(e) = self.start_audio() {
            crate::applog::warn(&format!("audio could not start: {e}"));
            self.schedule_audio_retry();
        }
    }

    /// Notices exited processes and failed captures, starts what is due, and keeps the
    /// buffer trimmed.
    fn poll(&mut self) {
        let now = Instant::now();
        let exited = self.video.as_mut().and_then(|run| run.child.exited());
        if let Some(exit) = exited {
            let target_state = self.target_state();
            if let Some(run) = self.video.take() {
                // What the exit is judged by: the first error and encoder lines too.
                let judged = format!("{exit}: {}", run.child.stderr_text());
                // What a user may see (a "Recording stopped" message): the last lines, as in
                // 1.1.2. The log line below has both.
                let shown = format!("{exit}: {}", run.child.stderr_tail());
                let age = run.child.age();
                let segments = read_list(&run.list).len();
                let line = format!(
                    "video ffmpeg exited after {:.1} s ({:?} capture of {}, {} on the {} path, \
                     {segments} segments closed; retries so far: encoder {}, capture {}): \
                     {exit}: {}",
                    age.as_secs_f64(),
                    self.mode,
                    target_state,
                    ffmpeg_name(self.cfg.encoder.clone()),
                    self.cfg.path.label(),
                    self.video_restarts.attempts,
                    self.video_restarts.capture_attempts,
                    run.child.stderr_summary(6)
                );
                if segments > 0 {
                    self.end_outage(true);
                }
                drop(run);
                lock(&self.view).video_pid = None;
                self.on_video_exit(age, &judged, &shown, &line);
            }
        }
        if self.step_trial.is_some() && self.step_recorded() {
            if let Some(trial) = self.step_trial.take() {
                self.prove_step(trial);
            }
        }
        if self.cfg.rate_control == RateControl::Quality
            && has_quality_mode(&self.cfg.encoder)
            && !self.cfg.quality_proven.load(Ordering::SeqCst)
            && self
                .video
                .as_ref()
                .is_some_and(|run| run.child.age() >= FALLBACK_PROVEN)
        {
            self.cfg.quality_proven.store(true, Ordering::SeqCst);
        }
        if self.constant_trial
            && self
                .video
                .as_ref()
                .is_some_and(|run| run.child.age() >= FALLBACK_PROVEN)
        {
            self.constant_trial = false;
            self.cfg.constant_fallback.store(true, Ordering::SeqCst);
            crate::applog::warn(&format!(
                "{} works with constant bitrate where its quality mode failed: using constant \
                 bitrate for the rest of this run (the encoder choice on disk is unchanged)",
                crate::encoder::ffmpeg_name(self.cfg.encoder.clone())
            ));
        }
        if self.video.is_none() && self.video_restart_at.is_some_and(|at| now >= at) {
            self.video_restart_at = None;
            self.start_video_or_retry();
        }
        let audio_failure = self
            .audio
            .as_mut()
            .and_then(|run| run.child.exited().or_else(|| run.capture.failure()));
        if let Some(why) = audio_failure {
            let tail = self
                .audio
                .as_ref()
                .map(|run| crate::applog::last_lines(&run.child.stderr_tail(), 6))
                .unwrap_or_default();
            self.on_audio_failure(&format!("{why}; {tail}"));
        }
        if self.audio.is_none() && self.audio_start_at.is_some_and(|at| now >= at) {
            self.audio_start_at = None;
            self.begin_audio();
        }
        if self.video_down_since.is_some()
            && self.video.as_ref().is_some_and(|run| closed_a_segment(&run.list))
        {
            self.end_outage(true);
        }
        let lists_size = self.lists_size();
        if lists_size != self.lists_size
            || now.duration_since(self.last_housekeeping) >= HOUSEKEEPING_INTERVAL
        {
            self.last_housekeeping = now;
            self.lists_size = lists_size;
            self.housekeeping();
        }
    }

    /// Whether the current video run, after a step ([`Session::step_trial`]), has produced
    /// real output: it has lasted [`FALLBACK_PROVEN`] and closed at least one segment. A run
    /// that merely stays alive (a filter stalled on its first frame, a minimised window that
    /// delivers no frames) proves nothing.
    fn step_recorded(&self) -> bool {
        self.video
            .as_ref()
            .is_some_and(|run| recorded(run.child.age(), &run.list))
    }

    /// The video run ended on its own after `age`. `judged` is what the exit is classified
    /// by (exit, first error and encoder lines, last lines); `shown` the short form a failure
    /// message shows.
    fn on_video_exit(&mut self, age: Duration, judged: &str, shown: &str, line: &str) {
        let run = RunEnd {
            encoder: &self.cfg.encoder,
            mode: self.cfg.rate_control,
            age,
            message: judged,
            quality_proven: self.cfg.quality_proven.load(Ordering::SeqCst),
            stepping: self.stepping,
            window_capture: self.mode == CaptureMode::Window
                && self.cfg.source == RecordSource::Capture,
        };
        let action = on_exit(&run, &mut self.pipeline_failures, &mut self.video_restarts);
        let OnExit::CaptureEnded(next) = action else {
            crate::applog::warn(line);
            match action {
                OnExit::ConstantBitrate => self.fall_back_to_constant_bitrate(shown),
                OnExit::RetryPath => self.video_restart_at = Some(Instant::now() + PIPELINE_RETRY),
                OnExit::StepDown => self.step_down(judged, shown),
                OnExit::Ordinary(next) | OnExit::CaptureEnded(next) => self.after_video_exit(next, shown),
            }
            return;
        };
        let now = Instant::now();
        if self.video_down_since.is_none() {
            self.video_down_since = Some(now);
            lock(&self.view).video_down_since = Some(now);
        }
        self.outage_tries = self.outage_tries.saturating_add(1);
        if log_capture_end(self.outage_tries, self.outage_logged_at, now) {
            self.outage_logged_at = Some(now);
            let down = self
                .video_down_since
                .map_or(0, |at| now.saturating_duration_since(at).as_secs());
            crate::applog::warn(line);
            let what = match &next {
                AfterExit::RetryIn(delay) => format!("next try in {} s", delay.as_secs()),
                other => format!("{other:?}"),
            };
            crate::applog::warn(&format!(
                "the capture ended or failed, not the encoder: keeping {} (try {} of this \
                 outage, down for {down} s, {what}; the encoder's retries stay at {}{})",
                ffmpeg_name(self.cfg.encoder.clone()),
                self.outage_tries,
                self.video_restarts.attempts,
                if self.outage_tries == CAPTURE_LOGGED_TRIES {
                    "; from now on logged at most every 30 s"
                } else {
                    ""
                }
            ));
        }
        self.after_video_exit(next, shown)
    }

    /// Video is no longer down ([`Session::video_down_since`]), here and in the [`View`]:
    /// it `recorded` again (logged with the outage's length), or it stopped on purpose
    /// (paused, failed).
    fn end_outage(&mut self, recorded: bool) {
        if let Some(at) = self.video_down_since.take() {
            if recorded {
                crate::applog::info(&format!(
                    "video records again after the capture was down for {:.1} s ({} tries)",
                    at.elapsed().as_secs_f64(),
                    self.outage_tries
                ));
            }
            lock(&self.view).video_down_since = None;
        }
        self.outage_tries = 0;
        self.outage_logged_at = None;
    }

    fn after_video_exit(&mut self, next: AfterExit, message: &str) {
        match next {
            AfterExit::FallBackToMonitor => {
                // Window capture does not work for this window: use its monitor instead.
                crate::applog::warn("window capture keeps failing: falling back to monitor capture");
                self.mode = CaptureMode::Monitor;
                // Window capture, not the quality mode, may have been what failed: a working
                // monitor run does not prove constant bitrate for later sessions.
                self.constant_trial = false;
                self.start_video_or_retry();
            }
            AfterExit::RetryIn(delay) => self.video_restart_at = Some(Instant::now() + delay),
            AfterExit::GiveUp if self.cfg.encoder != VideoEncoder::Cpu => {
                self.fall_back_to_cpu(message)
            }
            AfterExit::GiveUp => self.give_up(message),
        }
    }

    /// Video failed for good with the CPU encoder too (or with no step left): the details
    /// go to the log, the user sees [`VIDEO_FAILED_MESSAGE`].
    fn give_up(&mut self, message: &str) {
        crate::applog::error(&format!(
            "video with {} on the {} path keeps failing; stopping ({})",
            ffmpeg_name(self.cfg.encoder.clone()),
            self.cfg.path.label(),
            crate::applog::last_lines(message, 6)
        ));
        self.fail(VIDEO_FAILED_MESSAGE.to_string());
    }

    /// The hardware encoder's retries are used up (runs that encoded frames, or capture
    /// errors, kept ending): tries this session once more with the CPU encoder. Capture
    /// starts over in the configured mode, with fresh retries; if the CPU encoder also gives
    /// up, the session fails as before. Kept for this app run only once it works: such
    /// failures may be passing (a driver reset after minutes of recording), so nothing is
    /// written to the encoder cache.
    fn fall_back_to_cpu(&mut self, message: &str) {
        crate::applog::warn(&format!(
            "video with {} on the {} path keeps failing ({}); retrying with the CPU encoder ({})",
            ffmpeg_name(self.cfg.encoder.clone()),
            self.cfg.path.label(),
            crate::applog::last_lines(message, 3),
            ffmpeg_name(VideoEncoder::Cpu)
        ));
        self.switch_to(VideoEncoder::Cpu, InputPath::Download, StepTrial::ThisRun);
    }

    /// The encoder encoded nothing on its path [`PIPELINE_FAILURES_FOR_STEP`] times in a row
    /// (see [`pipeline_failed`]): tries the encoder's next path at once, then the CPU encoder
    /// ([`next_step`]). What works may be remembered on disk once it has recorded
    /// ([`persist_step`]). `judged` (the full exit text) goes to the log, `shown` to a failure.
    fn step_down(&mut self, judged: &str, shown: &str) {
        let Some((encoder, path)) = next_step(&self.cfg.encoder, self.cfg.path) else {
            self.give_up(shown);
            return;
        };
        let next = if encoder == VideoEncoder::Cpu {
            format!("the CPU encoder ({})", ffmpeg_name(encoder.clone()))
        } else {
            format!("{} on the {} path", ffmpeg_name(encoder.clone()), path.label())
        };
        crate::applog::warn(&format!(
            "video with {} on the {} path encoded nothing {} times in a row (each run ended \
             within {} s: the encoder or its input failed, not the capture; last: {}); trying {next}",
            ffmpeg_name(self.cfg.encoder.clone()),
            self.cfg.path.label(),
            self.pipeline_failures,
            PIPELINE_FAILURE_WINDOW.as_secs(),
            crate::applog::last_lines(judged, 3),
        ));
        let from = Choice {
            encoder: self.cfg.encoder.clone(),
            path: self.cfg.path,
            mode: self.cfg.rate_control,
        };
        self.stepping = true;
        self.switch_to(encoder, path, StepTrial::Remember { from });
    }

    /// Records with `encoder` on `path` from now on, with fresh retries and capture back in
    /// its configured mode, in the mode [`step_mode`] gives; `trial` says what happens once it
    /// has recorded.
    fn switch_to(&mut self, encoder: VideoEncoder, path: InputPath, trial: StepTrial) {
        self.stop_video();
        let constant_proven = self.cfg.constant_fallback.load(Ordering::SeqCst);
        self.cfg.rate_control = step_mode(&encoder, self.start_mode, constant_proven);
        self.cfg.encoder = encoder;
        self.cfg.path = path;
        self.step_trial = Some(trial);
        self.pipeline_failures = 0;
        self.constant_trial = false;
        self.video_restarts = VideoRestarts::default();
        self.video_restart_at = None;
        self.mode = self.cfg.capture_mode.clone();
        if self.mode != CaptureMode::Monitor {
            self.paused = false;
        }
        self.start_video_or_retry();
    }

    /// The step has recorded ([`Session::step_recorded`]): later sessions of this app run
    /// start with it, and [`persist_step`] decides what is written to the encoder cache.
    fn prove_step(&mut self, trial: StepTrial) {
        let choice = Choice {
            encoder: self.cfg.encoder.clone(),
            path: self.cfg.path,
            mode: self.cfg.rate_control,
        };
        *lock(&self.cfg.stepped) = Some((choice.encoder.clone(), choice.path));
        // The new path works: from now on a quality rejection on it is one again (it gets
        // constant bitrate on the same path, not a step to the CPU encoder).
        self.stepping = false;
        // The probe's thread, if any, ends on its own (one probe, killed at its timeout).
        let _ = persist_step(&trial, self.cfg.remember.as_ref(), &choice);
    }

    /// The hardware encoder refused its quality mode when it opened (an older GPU or driver
    /// may reject it while recording although the probe passed; see [`quality_rejected`]):
    /// before any other fallback,
    /// this session tries the same encoder and capture with the constant-bitrate arguments
    /// of earlier versions, with fresh retries. If that fails too, the usual chain follows
    /// (retries, monitor capture, the CPU encoder).
    fn fall_back_to_constant_bitrate(&mut self, message: &str) {
        crate::applog::warn(&format!(
            "{} rejected its quality mode ({}); retrying with constant bitrate",
            crate::encoder::ffmpeg_name(self.cfg.encoder.clone()),
            crate::applog::last_lines(message, 3)
        ));
        self.stop_video();
        self.cfg.rate_control = RateControl::Constant;
        self.constant_trial = true;
        self.video_restarts = VideoRestarts::default();
        self.video_restart_at = None;
        self.start_video_or_retry();
    }

    fn start_video_or_retry(&mut self) {
        if let Err(err) = self.start_video() {
            let next = self.video_restarts.retry();
            self.after_video_exit(next, &err.to_string());
        }
    }

    /// Stops everything and reports `Failed`; a retarget starts over (and the engine starts
    /// a failed recording again later, see `engine/revive.rs`).
    fn fail(&mut self, message: String) {
        self.stop_video();
        self.stop_audio();
        self.video_restart_at = None;
        self.audio_start_at = None;
        self.end_outage(false);
        if self.failed.is_none() {
            self.failed = Some(message);
        }
    }

    fn on_audio_failure(&mut self, why: &str) {
        crate::applog::warn(&format!("audio recording failed: {why}"));
        if self.audio_started.elapsed() >= STABLE_RUN {
            self.audio_attempts = 0;
        }
        match next_backoff(self.audio_attempts) {
            Some(delay) => {
                self.audio_attempts += 1;
                self.restart_all(delay);
            }
            None => {
                // Give up on audio for this session: keep recording video only.
                self.stop_audio();
                self.audio_start_at = None;
                #[cfg(test)]
                {
                    lock(&self.view).audio_gave_up = true;
                }
            }
        }
    }

    /// After audio failed to start: try again after the next backoff delay, or give up and
    /// record video only.
    fn schedule_audio_retry(&mut self) {
        self.audio_start_at = next_backoff(self.audio_attempts).map(|delay| Instant::now() + delay);
        self.audio_attempts = self.audio_attempts.saturating_add(1);
    }

    /// Stops both processes, moves to a new epoch (clearing the buffer), starts video now
    /// and audio after `audio_delay`.
    fn restart_all(&mut self, audio_delay: Duration) {
        self.stop_video();
        self.stop_audio();
        let epoch = unix_seconds().max(self.epoch + 1);
        let dir = self.cfg.dir.join(epoch.to_string());
        if let Err(err) = std::fs::create_dir_all(&dir) {
            self.fail(format!("cannot create the buffer folder: {err}"));
            return;
        }
        self.graveyard
            .push(std::mem::replace(&mut self.dir, dir.clone()));
        self.epoch = epoch;
        self.epoch_audio_layout = None;
        lock(&self.view).buffer = dir;
        self.report = SourceReport::default();
        if audio_delay.is_zero() {
            if let Err(e) = self.start_audio() {
                crate::applog::warn(&format!("audio could not start: {e}"));
                self.schedule_audio_retry();
            }
        } else {
            self.audio_start_at = Some(Instant::now() + audio_delay);
        }
        self.video_restart_at = None;
        if !self.paused {
            self.start_video_or_retry();
        }
    }

    fn start_video(&mut self) -> Result<()> {
        if self.paused {
            return Ok(());
        }
        let start_number = next_number(&self.dir, "v_");
        let spec = VideoSpec {
            mode: self.mode.clone(),
            target: self.capture_target(),
            encoder: self.cfg.encoder.clone(),
            fps: self.cfg.settings.fps,
            max_height: self.cfg.settings.max_height,
            bitrate: self.cfg.settings.bitrate.clone(),
            rate_control: self.cfg.rate_control,
            path: self.cfg.path,
            epoch: self.epoch,
            buffer_dir: self.dir.clone(),
            start_number,
            pointer: self.cfg.desktop.is_some(),
        };
        let mut args = video_args(&spec);
        let list = self.dir.join(video_list_name(start_number));
        set_segment_list(&mut args, &list);
        if self.cfg.source != RecordSource::Capture {
            args = test_source_args(args, self.cfg.settings.fps, self.test_codec());
        }
        let child = FfmpegChild::spawn(&self.cfg.ffmpeg, &args)?;
        self.video_runs = self.video_runs.saturating_add(1);
        lock(&self.view).video_pid = Some(child.id());
        self.video = Some(VideoRun { child, list });
        Ok(())
    }

    /// What the test source's video process does (see [`test_source_args`]): with the CPU
    /// encoder it records; with a hardware one the encoder is missing, except for
    /// `LavfiQualityRejected`, where it records in constant bitrate and refuses its
    /// parameters in the quality mode.
    fn test_codec(&self) -> TestCodec {
        #[cfg(test)]
        if self.cfg.source == RecordSource::LavfiEndsCleanly {
            return TestCodec::EndsCleanly;
        }
        #[cfg(test)]
        if self.cfg.source == RecordSource::LavfiCaptureLost {
            return if self.video_runs == 0 { TestCodec::EndsCleanly } else { TestCodec::CaptureLost };
        }
        if self.cfg.encoder == VideoEncoder::Cpu {
            return TestCodec::Works;
        }
        #[cfg(test)]
        if self.cfg.source == RecordSource::LavfiOnlyDownload {
            return match self.cfg.path {
                InputPath::Download => TestCodec::Works,
                _ => TestCodec::Missing,
            };
        }
        #[cfg(test)]
        if self.cfg.source == RecordSource::LavfiEndsAfterFrames {
            return TestCodec::Brief;
        }
        #[cfg(test)]
        if self.cfg.source == RecordSource::LavfiQualityRejected {
            return match self.cfg.rate_control {
                RateControl::Constant => TestCodec::Works,
                RateControl::Quality => TestCodec::Rejects,
            };
        }
        TestCodec::Missing
    }

    /// For the log of a video exit: what was captured and whether it is still there (the
    /// window and the game's process, or the screen's output), so a capture that ended can
    /// be told from one whose window or screen went away.
    fn target_state(&self) -> String {
        let target = &self.cfg.target;
        let yes_no = |b: bool| if b { "yes" } else { "no" };
        if self.cfg.source != RecordSource::Capture {
            return "a test source".into();
        }
        let screen = match crate::platform::monitor_size(target.monitor_index) {
            Some((w, h)) => format!("screen output {} ({w}x{h})", target.monitor_index),
            None => format!("screen output {} (not found now)", target.monitor_index),
        };
        if self.cfg.desktop.is_some() {
            return format!("the desktop, {screen}");
        }
        format!(
            "window {:#x} (still there: {}; game process {} alive: {}; {screen})",
            target.hwnd,
            yes_no(crate::platform::window_exists(target.hwnd)),
            target.pid,
            yes_no(crate::platform::process_alive(target.pid)),
        )
    }

    /// The target, with the monitor's native size in Monitor mode (detection reports the
    /// window's client size; the bitrate must follow what `ddagrab` records).
    fn capture_target(&self) -> CaptureTarget {
        let mut target = self.cfg.target.clone();
        if self.mode == CaptureMode::Monitor && self.cfg.source == RecordSource::Capture {
            if let Some((width, height)) = crate::platform::monitor_size(target.monitor_index) {
                (target.width, target.height) = (width, height);
            }
        }
        target
    }

    fn start_audio(&mut self) -> Result<()> {
        let id = AUDIO_RUNS.fetch_add(1, Ordering::SeqCst);
        let pipe = audio::pipe_name((u64::from(std::process::id()) << 32) | (id & 0xffff_ffff));
        // Sending on the channel never blocks, as `on_report` must not.
        let sender = self.commands.clone();
        let on_report = Box::new(move |report| {
            let _ = sender.send(Command::Report(id, report));
        });
        let settings = self.cfg.settings.audio.clone();
        let capture = self.cfg.audio.start(
            self.cfg.audio_mode.clone(),
            self.cfg.target.pid,
            settings.clone(),
            &pipe,
            on_report,
        )?;
        let labels = capture.labels();
        let expected = slot_labels(self.cfg.audio_mode.clone(), &settings);
        if labels != expected {
            return Err(AppError::InvalidInput(format!(
                "audio capture streams {labels:?}, expected {expected:?}"
            )));
        }
        let spec = AudioSpec {
            pipe,
            slots: labels.len() as u32,
            epoch: self.epoch,
            buffer_dir: self.dir.clone(),
            start_number: next_number(&self.dir, "a_"),
        };
        let child = FfmpegChild::spawn(&self.cfg.ffmpeg, &audio_args(&spec))?;
        self.epoch_audio_layout = Some(labels.clone());
        {
            let mut view = lock(&self.view);
            view.labels = labels;
            view.audio_pid = Some(child.id());
            #[cfg(test)]
            {
                view.audio_gave_up = false;
            }
        }
        self.audio = Some(AudioRun { id, child, capture });
        self.audio_started = Instant::now();
        Ok(())
    }

    fn stop_video(&mut self) {
        if let Some(run) = self.video.take() {
            // A run that produced output breaks a series of pipeline failures, whether it
            // exits or is stopped (a background pause, a restart after an audio failure).
            if produced_output(run.child.age(), &run.list) {
                self.pipeline_failures = 0;
            }
            run.child.stop();
        }
        lock(&self.view).video_pid = None;
    }

    fn stop_audio(&mut self) {
        if let Some(run) = self.audio.take() {
            run.child.stop();
            drop(run.capture);
        }
        {
            let mut view = lock(&self.view);
            view.labels = Vec::new();
            view.audio_pid = None;
        }
        self.report = SourceReport::default();
    }

    /// Bytes in the current epoch's segment lists (a cheap "did a segment close" check).
    fn lists_size(&self) -> u64 {
        let size = |p: &Path| std::fs::metadata(p).map_or(0, |m| m.len());
        let video = video_lists(&self.dir)
            .last()
            .map_or(0, |(_, list)| size(list));
        video + size(&self.dir.join(AUDIO_LIST))
    }

    /// Deletes segments older than the clip length (plus a margin) and old epoch folders,
    /// unless a save is reading them.
    /// Current-epoch segments go through [`delete_round`] (a capped batch under the `View`
    /// lock); old epoch folders are deleted on a background thread.
    fn housekeeping(&mut self) {
        let keep_seconds = {
            let view = lock(&self.view);
            if view.saves > 0 {
                return;
            }
            view.keep_seconds
        };
        // Old epoch folders, on a background thread: no save held one at the check above,
        // and a save that begins later reads only the current epoch.
        delete_in_background(std::mem::take(&mut self.graveyard));
        // A finished run's list goes once all its segments have.
        let lists = video_lists(&self.dir);
        let current = self.video.as_ref().and(lists.last()).map(|(n, _)| *n);
        for (number, list) in lists {
            let all_gone = read_list(&list)
                .iter()
                .all(|s| !self.dir.join(&s.file).exists());
            if Some(number) != current && all_gone {
                let _ = std::fs::remove_file(list);
            }
        }
        let keep = keep_seconds.saturating_add(KEEP_EXTRA_SECONDS);
        let mut victims = trim_victims(&self.dir, "v_", &video_segments(&self.dir), keep);
        victims.extend(trim_victims(
            &self.dir,
            "a_",
            &audio_segments(&self.dir),
            keep,
        ));
        delete_round(&self.view, keep_seconds, &victims);
    }
}

/// Deletes up to [`DELETES_PER_ROUND`] of `victims` (chosen for `keep_seconds` without the
/// lock) while holding the `View` lock, after re-checking that no save has begun and the
/// clip length is unchanged: a save registers under that lock, so it either sees these
/// files already gone (older than anything it needs) or this round deletes nothing.
/// Returns how many were deleted.
pub(crate) fn delete_round(view: &Mutex<View>, keep_seconds: u32, victims: &[PathBuf]) -> usize {
    let view = lock(view);
    if view.saves > 0 || view.keep_seconds != keep_seconds {
        return 0;
    }
    let batch = &victims[..victims.len().min(DELETES_PER_ROUND)];
    for file in batch {
        let _ = std::fs::remove_file(file);
    }
    drop(view);
    batch.len()
}

impl Drop for Session {
    fn drop(&mut self) {
        self.stop_video();
        self.stop_audio();
    }
}

/// Points `-segment_list` at `list`: each video run gets its own list, because ffmpeg
/// starts a run's list afresh.
fn set_segment_list(args: &mut [String], list: &Path) {
    if let Some(i) = args.iter().position(|a| a == "-segment_list") {
        if let Some(value) = args.get_mut(i + 1) {
            *value = list.to_string_lossy().into_owned();
        }
    }
}

/// Whether a video run that ended after `age` with `message` (exit and stderr tail) counts as
/// `encoder` rejecting its quality mode: an encoder that has one, running in it, that ended
/// within [`EARLY_EXIT`] with an encoder-open error (see [`is_encoder_rejection`]), and only
/// while no quality-mode run has yet lasted [`FALLBACK_PROVEN`] in this app run (`proven`): a
/// window that closes at once or a driver reset is no rejection.
fn quality_rejected(
    encoder: &VideoEncoder,
    mode: RateControl,
    age: Duration,
    message: &str,
    proven: bool,
) -> bool {
    mode == RateControl::Quality
        && has_quality_mode(encoder)
        && age < EARLY_EXIT
        && !proven
        && is_encoder_rejection(message)
}

/// How a session that switched encoder or path treats the switch once it has recorded
/// ([`Session::step_recorded`]); see [`persist_step`].
#[derive(Debug, Clone, PartialEq)]
enum StepTrial {
    /// After runs that encoded nothing ([`pipeline_failed`]) with `from`: the encoder or
    /// path cannot encode the capture's frames on this machine, so the step may be written
    /// to the encoder cache (for this driver and app version) as well as used for this app run.
    Remember { from: Choice },
    /// After the ordinary retries ran out ([`Session::fall_back_to_cpu`]): failures after
    /// frames, capture errors, failures that may pass. This app run only.
    ThisRun,
}

/// What is written to the encoder cache once a step has recorded (`to`), as `trial` says:
/// - [`StepTrial::ThisRun`], no cache to write to, or a retired choice (the user switched
///   FFmpeg since the step began, [`RememberChoice::retired`]): nothing.
/// - A step to another path of the hardware encoder: `to`, at once.
/// - A step to the CPU encoder: only if the hardware encoder's own download-path probe
///   (capture-independent, about 0.5 s) gives a definite failure of the pipeline now
///   ([`ProbeResult::Failed`]). Any other outcome (it works; the session could not be
///   opened, memory ran out, the device was lost; a timeout; cancelled; a rejection of only
///   the quality mode; ffmpeg could not start) says nothing settled about the encoder, so
///   the CPU encoder is kept for this app run only. The probe runs on a thread of its own,
///   returned, so the session keeps recording meanwhile; it is killed at its timeout.
fn persist_step(
    trial: &StepTrial,
    remember: Option<&RememberChoice>,
    to: &Choice,
) -> Option<std::thread::JoinHandle<()>> {
    let (StepTrial::Remember { from }, Some(remember)) = (trial, remember) else {
        crate::applog::warn(&format!(
            "{} works where the earlier choice failed: using it for the rest of this run \
             (the encoder choice on disk is unchanged)",
            to.describe()
        ));
        return None;
    };
    let retired = |remember: &RememberChoice, to: &Choice| {
        let retired = remember.retired.load(Ordering::SeqCst);
        if retired {
            crate::applog::info(&format!(
                "not remembering {}: FFmpeg was switched since the step began",
                to.describe()
            ));
        }
        retired
    };
    if to.encoder != VideoEncoder::Cpu {
        crate::applog::warn(&format!(
            "{} works where the earlier path encoded nothing: using it from now on",
            to.describe()
        ));
        if !retired(remember, to) {
            (remember.write)(to);
        }
        return None;
    }
    let hardware = Choice { path: InputPath::Download, ..from.clone() };
    let (remember, to) = (remember.clone(), to.clone());
    let probe = move || {
        let result = (remember.probe)(&hardware);
        let outcome = ProbeResult::from(result.clone());
        let reason = result.err().unwrap_or_else(|| "it works".into());
        if outcome != ProbeResult::Failed {
            crate::applog::warn(&format!(
                "{} works where {} encoded nothing; the hardware encoder's test encode now \
                 settles nothing ({outcome:?}: {reason}): using the CPU encoder for the rest of \
                 this run only (the encoder choice on disk is unchanged)",
                to.describe(),
                hardware.describe()
            ));
            return;
        }
        crate::applog::warn(&format!(
            "{} works where {} encoded nothing, and the hardware encoder fails its test \
             encode now too ({reason}): using the CPU encoder from now on",
            to.describe(),
            hardware.describe()
        ));
        if !retired(&remember, &to) {
            (remember.write)(&to);
        }
    };
    std::thread::Builder::new()
        .name("overworld-step-probe".into())
        .spawn(probe)
        .ok()
}

/// How a video run ended, for [`on_exit`].
struct RunEnd<'a> {
    encoder: &'a VideoEncoder,
    mode: RateControl,
    age: Duration,
    /// Exit, and the first error and encoder lines and the last lines of stderr.
    message: &'a str,
    /// A quality-mode run has lasted [`FALLBACK_PROVEN`] in this app run.
    quality_proven: bool,
    /// The session stepped to another path after runs that encoded nothing: an encoder-open
    /// error is then the path's failure, not a rejection of the quality mode.
    stepping: bool,
    /// Window capture of a real window (it may fall back to monitor capture).
    window_capture: bool,
}

/// What a session does after a video run ended on its own.
#[derive(Debug, PartialEq)]
enum OnExit {
    /// The encoder rejected its quality mode ([`quality_rejected`]): constant bitrate on the
    /// same path.
    ConstantBitrate,
    /// The encoder or its path encoded nothing ([`pipeline_failed`]): the same path again
    /// after [`PIPELINE_RETRY`].
    RetryPath,
    /// That happened [`PIPELINE_FAILURES_FOR_STEP`] times in a row: the next path, then the
    /// CPU encoder ([`next_step`]).
    StepDown,
    /// The capture ended or failed ([`capture_ended`]: exit code 0, or an error of the
    /// capture), not the encoder: the capture's own retries ([`VideoRestarts::on_capture_end`]),
    /// which never give up and never switch the encoder.
    CaptureEnded(AfterExit),
    /// Anything else (failures after frames, failures that may pass): the ordinary retries
    /// and monitor fallback of 1.1.2, and once those run out the CPU encoder for this app
    /// run only.
    Ordinary(AfterExit),
}

/// The decision after a video run ended (`run`); `pipeline_failures` and `restarts` are the
/// session's counters. Any exit that is no pipeline failure resets `pipeline_failures`.
fn on_exit(run: &RunEnd, pipeline_failures: &mut u32, restarts: &mut VideoRestarts) -> OnExit {
    if !run.stepping
        && quality_rejected(run.encoder, run.mode, run.age, run.message, run.quality_proven)
    {
        return OnExit::ConstantBitrate;
    }
    if pipeline_failed(run.encoder, run.age, run.message) {
        *pipeline_failures += 1;
        return if *pipeline_failures >= PIPELINE_FAILURES_FOR_STEP {
            OnExit::StepDown
        } else {
            OnExit::RetryPath
        };
    }
    *pipeline_failures = 0;
    if capture_ended(run.message) {
        return OnExit::CaptureEnded(restarts.on_capture_end(run.window_capture, run.age));
    }
    OnExit::Ordinary(restarts.on_exit(run.window_capture, run.age))
}

/// Whether a run ended because of its capture, not its encoder: ffmpeg exited with code 0
/// ([`clean_exit`]: its input ended, as when a captured window closes or desktop duplication
/// is lost, which ffmpeg's demuxer takes as the end of the input), or the capture reported
/// an error ([`capture_failed`]). Desktop duplication is lost while a secure desktop (the
/// lock screen, a UAC prompt, Ctrl+Alt+Del) or an exclusive full-screen program has the
/// screen; that passes, and the CPU encoder would fail the same way.
///
/// Not when the graphics device was removed or reset and the encoder reported an error too:
/// an encoder fault can remove the device and so also fail the capture, and a repeatable one
/// must reach the encoder's chain (its CPU fallback) instead of being retried for ever.
fn capture_ended(message: &str) -> bool {
    clean_exit(message)
        || (capture_failed(message) && !(device_removed(message) && pipeline_error(message)))
}

/// Whether `message` says the graphics device was removed or reset
/// (`DXGI_ERROR_DEVICE_REMOVED` 887A0005, `DXGI_ERROR_DEVICE_RESET` 887A0007).
fn device_removed(message: &str) -> bool {
    let lower = message.to_ascii_lowercase();
    ["887a0005", "887a0007", "device_removed", "device removed", "device_reset"]
        .iter()
        .any(|m| lower.contains(m))
}

/// Whether `message` (as built in [`Session::poll`]: "ffmpeg exited with code N: ...") is
/// that of a run that exited with code 0.
fn clean_exit(message: &str) -> bool {
    message
        .strip_prefix("ffmpeg exited with code 0")
        .is_some_and(|rest| rest.is_empty() || rest.starts_with(':'))
}

/// The rate control a session records in after a step to `encoder`: constant bitrate for an
/// encoder without a quality mode, or once constant bitrate has proven itself in this app
/// run (`constant_proven`); otherwise the mode the session began with (`start`), so that a
/// constant-bitrate switch on a path that then failed is undone and what is remembered is
/// what later sessions use.
fn step_mode(encoder: &VideoEncoder, start: RateControl, constant_proven: bool) -> RateControl {
    if !has_quality_mode(encoder) || constant_proven {
        RateControl::Constant
    } else {
        start
    }
}

/// Whether a video run of `encoder` that ended after `age` with `message` (exit, and the
/// first error and encoder lines and the last lines of stderr) failed in the encoder or its
/// input path: a hardware encoder, ended within [`PIPELINE_FAILURE_WINDOW`], encoded no
/// frame ([`encoded_nothing`]), **an error line from the encoder or its filter chain**
/// ([`pipeline_error`]), no capture error ([`capture_failed`]) and no failure that may pass
/// ([`is_transient_failure`]: the encoder session could not be opened, memory ran out, the
/// device was lost). Wording the code does not recognise is no pipeline failure: it takes
/// the route of 1.1.2 (ordinary retries, the CPU encoder for this app run only, nothing
/// remembered). The field report of an AMD machine: `h264_amf` given the capture's D3D11
/// frames ends after 0.8 s with `[vost#0:0/h264_amf] Task finished with error` and "Output
/// file is empty, nothing was encoded", in window and monitor capture alike.
fn pipeline_failed(encoder: &VideoEncoder, age: Duration, message: &str) -> bool {
    *encoder != VideoEncoder::Cpu
        && !clean_exit(message)
        && age < PIPELINE_FAILURE_WINDOW
        && encoded_nothing(message)
        && pipeline_error(message)
        && !capture_failed(message)
        && !is_transient_failure(message)
}

/// Lower-case markers of a line written by the encoder (its output stream `[vost#…]`, its
/// task `[enc:…]`, the encoder itself, AMF's runtime) or by the path's filter chain.
const PIPELINE_SOURCES: [&str; 14] = [
    "[vost#",
    "[enc:",
    "[h264_amf",
    "[h264_nvenc",
    "[h264_qsv",
    "[amf @",
    "[vf#",
    "vpp_amf",
    "vpp_qsv",
    "hwmap",
    "hwdownload",
    "hwupload",
    "impossible to convert",
    "error reinitializing filters",
];

/// The input ended before a frame reached the encoder (a capture that died, typically): not
/// the encoder's failure, and the encoder task's end lines that follow are not either.
const INPUT_ENDED: &str = "could not open encoder before eof";
const TASK_END_LINES: [&str; 2] = ["task finished with error", "terminating thread with error"];

/// Whether `message` has an error line from the encoder or its filter chain (see
/// [`PIPELINE_SOURCES`]). Not "Could not open encoder before EOF", and, when that is
/// present, not the encoder task's end lines that merely follow from it.
fn pipeline_error(message: &str) -> bool {
    let input_ended = message.to_ascii_lowercase().contains(INPUT_ENDED);
    message.lines().any(|line| {
        let lower = line.to_ascii_lowercase();
        let from_pipeline = PIPELINE_SOURCES.iter().any(|s| lower.contains(s));
        let error = ["error", "fail", "invalid", "impossible", "not implemented", "unknown encoder"]
            .iter()
            .any(|m| lower.contains(m));
        let consequence = lower.contains(INPUT_ENDED)
            || (input_ended && TASK_END_LINES.iter().any(|m| lower.contains(m)));
        from_pipeline && error && !consequence
    })
}

/// Whether a run that lasted `age`, writing the segment list `list`, has recorded: it lasted
/// [`FALLBACK_PROVEN`] and closed at least one segment (a complete list line).
fn recorded(age: Duration, list: &Path) -> bool {
    age >= FALLBACK_PROVEN && closed_a_segment(list)
}

/// Whether a run that lasted `age`, writing `list`, produced output: it closed a segment, or
/// lasted longer than a pipeline failure can ([`PIPELINE_FAILURE_WINDOW`]). Such a run ends
/// a series of pipeline failures when it is stopped, as when it exits.
fn produced_output(age: Duration, list: &Path) -> bool {
    age >= PIPELINE_FAILURE_WINDOW || closed_a_segment(list)
}

fn closed_a_segment(list: &Path) -> bool {
    !read_list(list).is_empty()
}

/// Whether ffmpeg's output says no frame was encoded: its final `frame=` count is 0, or one
/// of its messages for an output that got nothing (also when no encoder could be opened).
fn encoded_nothing(message: &str) -> bool {
    let frames = message
        .lines()
        .rev()
        .find_map(|line| line.trim_start().strip_prefix("frame="))
        .and_then(|rest| rest.split_whitespace().next())
        .and_then(|count| count.parse::<u64>().ok());
    if let Some(frames) = frames {
        return frames == 0;
    }
    [
        "Output file is empty, nothing was encoded",
        "Nothing was written into output file",
        "Could not open encoder",
        "Error while opening encoder",
        "Error selecting an encoder",
    ]
    .iter()
    .any(|marker| message.contains(marker))
}

/// Whether ffmpeg's output shows the capture failing: an error line of `gfxcapture` or
/// `ddagrab` (ffmpeg names them `[Parsed_gfxcapture_0 @ …]`, `[Parsed_ddagrab_0 @ …]`), or
/// ffmpeg's demuxing error (the window closed, the desktop could not be duplicated). Such
/// failures take the capture's own retries and the monitor fallback (see [`capture_ended`]).
fn capture_failed(message: &str) -> bool {
    message.lines().any(|line| {
        let lower = line.to_ascii_lowercase();
        // Each `[tag @ …]` or `[tag]` of the line (the first line also carries the exit text
        // before its tag).
        let capture = lower.split('[').skip(1).any(|rest| {
            let tag = rest.split([' ', ']']).next().unwrap_or("");
            tag.contains("gfxcapture") || tag.contains("ddagrab") || tag.starts_with("in#0")
        });
        let bad = ["error", "fail", "closed", "lost", "invalid", "denied"]
            .iter()
            .any(|m| lower.contains(m));
        (capture && bad) || lower.contains("error during demuxing")
    })
}

/// What the test source's encoder does.
#[derive(Debug, Clone, Copy, PartialEq)]
enum TestCodec {
    /// A software codec that records.
    Works,
    /// A codec ffmpeg does not have: fails at once like a hardware encoder that cannot record.
    Missing,
    /// A software codec that records 1 s of frames, then fails (an encoder error).
    Brief,
    /// A software codec whose input ends after 1 s of frames: ffmpeg exits with code 0.
    EndsCleanly,
    /// An input that cannot open (`[in#0] Error opening input`), like a capture that cannot
    /// start.
    CaptureLost,
    /// A software codec given parameters it refuses when it opens, like an encoder rejecting
    /// its quality mode.
    Rejects,
}

/// Test source: the window or monitor input becomes a real-time `testsrc` and the encoder a
/// software one, keeping the epoch, keyframe and segment arguments (see [`TestCodec`]).
fn test_source_args(args: Vec<String>, fps: u32, codec: TestCodec) -> Vec<String> {
    let name = match codec {
        TestCodec::Works
        | TestCodec::Rejects
        | TestCodec::Brief
        | TestCodec::EndsCleanly
        | TestCodec::CaptureLost => {
            "mpeg2video"
        }
        TestCodec::Missing => "overworld_unavailable_test_encoder",
    };
    let input = args.iter().position(|a| a == "-i").map(|i| i + 1);
    let filters = args.iter().position(|a| a == "-vf");
    let keyframes = args.iter().position(|a| a == "-force_key_frames");
    let (Some(input), Some(filters), Some(keyframes)) = (input, filters, keyframes) else {
        return args;
    };
    let mut out: Vec<String> = args[..filters].to_vec();
    let duration = if codec == TestCodec::EndsCleanly { ":duration=1" } else { "" };
    out[input] = if codec == TestCodec::CaptureLost {
        "overworld_lost_capture".to_string()
    } else {
        format!("testsrc=size=320x240:rate={fps}{duration},realtime")
    };
    // Brief: after `fps` frames the picture size changes, which the encoder refuses: the run
    // ends with an encoder error after frames (exit code not 0), not a clean end of its input.
    let brief = if codec == TestCodec::Brief {
        format!(r",scale=w='if(gt(n\,{fps})\,640\,320)':h=240:eval=frame")
    } else {
        String::new()
    };
    for a in [
        "-vf",
        &format!("fps={fps}{brief}"),
        "-c:v",
        name,
        "-g",
        &fps.to_string(),
        "-b:v",
        "2000k",
    ] {
        out.push(a.to_string());
    }
    if codec == TestCodec::Rejects {
        // "bitrate above max bitrate": mpeg2video refuses to open.
        out.extend(["-maxrate", "1k", "-bufsize", "1k"].map(String::from));
    }
    out.extend_from_slice(&args[keyframes..]);
    out
}

fn unix_seconds() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn video_crashes_back_off_then_give_up() {
        let mut r = VideoRestarts::default();
        let long = Duration::from_secs(10);
        assert_eq!(
            r.on_exit(true, long),
            AfterExit::RetryIn(Duration::from_secs(1))
        );
        assert_eq!(
            r.on_exit(true, long),
            AfterExit::RetryIn(Duration::from_secs(2))
        );
        assert_eq!(
            r.on_exit(false, Duration::from_millis(1)),
            AfterExit::RetryIn(Duration::from_secs(4))
        );
        assert_eq!(r.on_exit(true, long), AfterExit::GiveUp);
    }

    #[test]
    fn a_stable_run_resets_the_backoff() {
        let mut r = VideoRestarts {
            early_exits: 0,
            attempts: 3,
            capture_attempts: 0,
        };
        assert_eq!(
            r.on_exit(true, STABLE_RUN),
            AfterExit::RetryIn(Duration::from_secs(1))
        );
    }

    #[test]
    fn two_early_window_exits_in_a_row_fall_back_to_monitor() {
        let mut r = VideoRestarts::default();
        let early = Duration::from_millis(500);
        assert_eq!(
            r.on_exit(true, early),
            AfterExit::RetryIn(Duration::from_secs(1))
        );
        assert_eq!(r.on_exit(true, early), AfterExit::FallBackToMonitor);
        assert_eq!(r, VideoRestarts::default());
        // Not in a row: a run of 3 s or more in between.
        assert_eq!(
            r.on_exit(true, early),
            AfterExit::RetryIn(Duration::from_secs(1))
        );
        assert_eq!(
            r.on_exit(true, EARLY_EXIT),
            AfterExit::RetryIn(Duration::from_secs(2))
        );
        assert_eq!(
            r.on_exit(true, early),
            AfterExit::RetryIn(Duration::from_secs(4))
        );
        // Monitor capture (or a test source) never falls back.
        let mut m = VideoRestarts::default();
        assert_eq!(
            m.on_exit(false, early),
            AfterExit::RetryIn(Duration::from_secs(1))
        );
        assert_eq!(
            m.on_exit(false, early),
            AfterExit::RetryIn(Duration::from_secs(2))
        );
    }

    const REJECTED: &str = "exit code -22: [h264_nvenc @ 0] InitializeEncoder failed: invalid param (8) | \
        [vost#0:0/h264_nvenc] Error while opening encoder - maybe incorrect parameters such as bit_rate";
    const WINDOW_GONE: &str =
        "exit code 1: [gfxcapture @ 0] Capture item closed | Error during demuxing: I/O error";

    #[test]
    fn a_genuine_rejection_of_the_quality_mode_is_recognised() {
        use VideoEncoder::{Amf, Nvenc};
        let early = Duration::from_millis(400);
        for encoder in [Nvenc, Amf] {
            assert!(quality_rejected(&encoder, RateControl::Quality, early, REJECTED, false));
            assert!(!quality_rejected(&encoder, RateControl::Constant, early, REJECTED, false));
        }
    }

    #[test]
    fn a_splash_window_closing_at_once_is_no_rejection() {
        let early = Duration::from_millis(400);
        assert!(!quality_rejected(&VideoEncoder::Nvenc, RateControl::Quality, early, WINDOW_GONE, false));
    }

    #[test]
    fn a_driver_reset_after_the_quality_mode_worked_is_no_rejection() {
        // The quality mode already recorded for 3 s in this app run: a later early failure,
        // even one that reads like a rejection while the driver resets, is not one.
        let early = Duration::from_millis(400);
        assert!(!quality_rejected(&VideoEncoder::Nvenc, RateControl::Quality, early, REJECTED, true));
        // A run that lasted is no rejection either.
        assert!(!quality_rejected(&VideoEncoder::Nvenc, RateControl::Quality, EARLY_EXIT, REJECTED, false));
    }

    #[test]
    fn encoders_without_a_quality_mode_have_nothing_to_fall_back_from() {
        let early = Duration::from_millis(400);
        for encoder in [VideoEncoder::Qsv, VideoEncoder::Cpu] {
            assert!(!quality_rejected(&encoder, RateControl::Quality, early, REJECTED, false));
        }
    }

    /// The field report (an AMD machine), as the session sees it: exit, first error and
    /// encoder lines, last lines.
    const AMF_NOTHING_ENCODED: &str = "ffmpeg exited with code -1: \
        [vost#0:0/h264_amf @ 0] Task finished with error: Unknown error occurred\n\
        [vost#0:0/h264_amf @ 0] Terminating thread with error: Unknown error occurred\n\
        [out#0/segment @ 0] video:0KiB audio:0KiB subtitle:0KiB other streams:0KiB global headers:0KiB muxing overhead: unknown\n\
        [out#0/segment @ 0] Output file is empty, nothing was encoded\n\
        frame=    0 fps=0.0 q=0.0 Lsize=N/A time=N/A bitrate=N/A speed=N/A elapsed=0:00:00.80\n\
        Conversion failed!";

    #[test]
    fn a_hardware_run_that_encoded_nothing_at_once_is_a_pipeline_failure() {
        let early = Duration::from_millis(800);
        for encoder in [VideoEncoder::Amf, VideoEncoder::Nvenc, VideoEncoder::Qsv] {
            assert!(pipeline_failed(&encoder, early, AMF_NOTHING_ENCODED), "{encoder:?}");
        }
        // A vpp_amf that cannot start, and an encoder that is missing altogether.
        let filter = "ffmpeg exited with code -1: [AMF @ 0] DLL amfrt64.dll failed to open\n\
            [vf#0:0 @ 0] Error reinitializing filters!\n\
            [vost#0:0/h264_amf @ 0] [enc:h264_amf @ 0] Could not open encoder before EOF\n\
            frame=    0 fps=0.0 q=0.0 Lsize=       0KiB time=N/A bitrate=N/A speed=N/A elapsed=0:00:00.00";
        assert!(pipeline_failed(&VideoEncoder::Amf, early, filter));
        let missing = "ffmpeg exited with code -40: [vost#0:0 @ 0] Unknown encoder 'x'\n\
            [vost#0:0 @ 0] Error selecting an encoder";
        assert!(pipeline_failed(&VideoEncoder::Nvenc, early, missing));
    }

    #[test]
    fn capture_errors_late_failures_frames_and_the_cpu_encoder_keep_the_old_behaviour() {
        let early = Duration::from_millis(800);
        // The window closed, or the desktop could not be duplicated: a capture failure.
        let closed = format!("[gfxcapture @ 0] Capture item closed\n{AMF_NOTHING_ENCODED}");
        assert!(!pipeline_failed(&VideoEncoder::Amf, early, &closed));
        let demux = format!("[in#0/lavfi @ 0] Error during demuxing: I/O error\n{AMF_NOTHING_ENCODED}");
        assert!(!pipeline_failed(&VideoEncoder::Amf, early, &demux));
        let ddagrab = format!("[ddagrab @ 0] AcquireNextFrame failed: 887a0026\n{AMF_NOTHING_ENCODED}");
        assert!(!pipeline_failed(&VideoEncoder::Amf, early, &ddagrab));
        // Frames were encoded before it ended.
        let frames = AMF_NOTHING_ENCODED
            .replace("frame=    0", "frame=  412")
            .replace("Output file is empty, nothing was encoded", "");
        assert!(!pipeline_failed(&VideoEncoder::Amf, early, &frames));
        // Too late to be the encoder failing to start.
        assert!(!pipeline_failed(&VideoEncoder::Amf, PIPELINE_FAILURE_WINDOW, AMF_NOTHING_ENCODED));
        // The CPU encoder has nowhere to step down to.
        assert!(!pipeline_failed(&VideoEncoder::Cpu, early, AMF_NOTHING_ENCODED));
        // A run killed without a word says nothing about frames.
        assert!(!pipeline_failed(&VideoEncoder::Amf, early, "ffmpeg exited with code 1: "));
    }

    #[test]
    fn a_failure_that_may_pass_is_no_pipeline_failure() {
        // Nothing encoded at once, but for a reason that is not this pipeline's: the session
        // limit, memory, a lost device. These keep the ordinary retries.
        let early = Duration::from_millis(800);
        for cause in [
            "[h264_nvenc @ 0] OpenEncodeSessionEx failed: incompatible client key (21)",
            "[h264_nvenc @ 0] OpenEncodeSessionEx failed: out of memory (10)",
            "[h264_nvenc @ 0] EncodePicture failed!: encoder busy (19): (no details)",
            "[h264_nvenc @ 0] Failed locking bitstream buffer: lock busy (20): (no details)",
            "[h264_qsv @ 0] Error during encoding: device lost (-17)",
            "[d3d11va @ 0] Device removed: 0x887A0005",
            "[AVHWDeviceContext @ 0] DXGI_ERROR_DEVICE_RESET",
        ] {
            let message = format!("{cause}\n{AMF_NOTHING_ENCODED}");
            assert!(!pipeline_failed(&VideoEncoder::Nvenc, early, &message), "{cause}");
        }
    }

    /// The actions for `messages`, one early exit (0.8 s) each of an AMF quality-mode run in
    /// monitor capture, from fresh counters; `stepping` as [`RunEnd::stepping`].
    fn actions(stepping: bool, messages: &[&str]) -> Vec<OnExit> {
        let (mut failures, mut restarts) = (0, VideoRestarts::default());
        let encoder = VideoEncoder::Amf;
        messages
            .iter()
            .map(|message| {
                let run = RunEnd {
                    encoder: &encoder,
                    mode: RateControl::Quality,
                    age: Duration::from_millis(800),
                    message,
                    quality_proven: false,
                    stepping,
                    window_capture: false,
                };
                on_exit(&run, &mut failures, &mut restarts)
            })
            .collect()
    }

    /// The ordinary chain of 1.1.2: retries after 1, 2 and 4 s, then give up (a hardware
    /// encoder then falls back to the CPU encoder for this app run only).
    fn ordinary_chain() -> Vec<OnExit> {
        [1, 2, 4]
            .map(|s| OnExit::Ordinary(AfterExit::RetryIn(Duration::from_secs(s))))
            .into_iter()
            .chain([OnExit::Ordinary(AfterExit::GiveUp)])
            .collect()
    }

    #[test]
    fn failures_after_frames_and_passing_failures_take_the_ordinary_chain() {
        let frames = "ffmpeg exited with code -1: [vost#0:0/h264_amf @ 0] Error submitting video frame\n\
            frame=  412 fps= 60 q=-0.0 size=    2048KiB time=00:00:06.86";
        let busy = format!("[h264_nvenc @ 0] EncodePicture failed!: encoder busy (19)\n{AMF_NOTHING_ENCODED}");
        for message in [frames, busy.as_str()] {
            let four = [message; 4];
            assert_eq!(actions(false, &four), ordinary_chain(), "{message}");
        }
    }

    /// The field report (an AMD machine, desktop capture): the run ended with exit code 0,
    /// the capture's input having ended, with no error from the encoder. As the session
    /// sees it.
    const FIELD_REPORT_EXIT_0: &str = "ffmpeg exited with code 0: \
        Input #0, lavfi, from 'ddagrab=output_idx=0:framerate=60:draw_mouse=1':\n\
          Stream #0:0: Video: wrapped_avframe, d3d11, 2560x1440, 60 fps, 60 tbr, 1000k tbn\n\
        Stream mapping:\n\
          Stream #0:0 -> #0:0 (wrapped_avframe (native) -> h264 (h264_mf))\n\
        Press [q] to stop, [?] for help";
    /// Desktop duplication lost (a secure desktop, a full-screen switch): ffmpeg's demuxer
    /// takes the source's error as the end of its input and exits with code 0.
    const DDA_ACCESS_LOST: &str = "ffmpeg exited with code 0: \
        [Parsed_ddagrab_0 @ 0] AcquireNextFrame failed: 887a0026\n\
        [in#0/lavfi @ 0] Error during demuxing: Generic error in an external library\n\
        [out#0/segment @ 0] video:5120KiB audio:0KiB subtitle:0KiB other streams:0KiB global headers:0KiB muxing overhead: unknown\n\
        frame= 1812 fps= 60 q=-0.0 Lsize=N/A time=00:00:30.20 bitrate=N/A speed=   1x";
    /// A window that closed while it was captured (measured with the bundled ffmpeg).
    const WINDOW_CLOSED_EXIT_0: &str = "ffmpeg exited with code 0: \
        [Parsed_gfxcapture_0 @ 0] Capture item closed\n\
        [out#0/segment @ 0] video:273KiB audio:0KiB subtitle:0KiB other streams:0KiB global headers:0KiB muxing overhead: unknown\n\
        frame=  212 fps= 60 q=-0.0 Lsize=N/A time=00:00:00.00 bitrate=N/A speed=   0x elapsed=0:00:03.54";
    /// Desktop duplication could not start (no access to the desktop right now).
    const DDA_NO_ACCESS: &str = "ffmpeg exited with code -542398533: \
        [Parsed_ddagrab_0 @ 0] Failed to DuplicateOutput: E_ACCESSDENIED\n\
        [in#0 @ 0] Error opening input: Generic error in an external library";

    /// The capture's own retries: after 1, 2 and 4 s, then every 5 s, never giving up.
    fn capture_chain(n: usize) -> Vec<OnExit> {
        [1, 2, 4]
            .into_iter()
            .chain(std::iter::repeat(5))
            .take(n)
            .map(|s| OnExit::CaptureEnded(AfterExit::RetryIn(Duration::from_secs(s))))
            .collect()
    }

    #[test]
    fn a_capture_that_ends_or_fails_never_gives_up_and_never_leaves_the_hardware_encoder() {
        let gfx = format!("[gfxcapture @ 0] Failed to capture frame: access lost\n{AMF_NOTHING_ENCODED}");
        for message in [
            FIELD_REPORT_EXIT_0,
            DDA_ACCESS_LOST,
            WINDOW_CLOSED_EXIT_0,
            DDA_NO_ACCESS,
            WINDOW_GONE,
            gfx.as_str(),
            "ffmpeg exited with code 0",
        ] {
            assert_eq!(actions(false, &[message; 12]), capture_chain(12), "{message}");
        }
    }

    #[test]
    fn capture_endings_do_not_use_up_the_encoders_retries() {
        let frames = "ffmpeg exited with code -1: [vost#0:0/h264_amf @ 0] Error submitting video frame\n\
            frame=  412 fps= 60 q=-0.0 size=    2048KiB time=00:00:06.86";
        let mut messages = vec![DDA_ACCESS_LOST; 6];
        messages.extend([frames; 4]);
        let got = actions(false, &messages);
        assert_eq!(got[..6], capture_chain(6)[..]);
        // The encoder's own failures still get their full chain (1, 2, 4 s, then give up).
        assert_eq!(got[6..], ordinary_chain()[..]);
        // And the other way round: the encoder's retries do not shorten the capture's.
        let mut messages = vec![frames; 3];
        messages.extend([DDA_ACCESS_LOST; 3]);
        let got = actions(false, &messages);
        assert_eq!(got[3..], capture_chain(3)[..]);
    }

    #[test]
    fn a_long_run_starts_the_capture_retries_over() {
        let mut restarts = VideoRestarts::default();
        let early = Duration::from_millis(800);
        for _ in 0..7 {
            restarts.on_capture_end(false, early);
        }
        assert_eq!(restarts.on_capture_end(false, early), AfterExit::RetryIn(Duration::from_secs(5)));
        assert_eq!(capture_retry_delay(u32::MAX), Duration::from_secs(5));
        assert_eq!(restarts.on_capture_end(false, STABLE_RUN), AfterExit::RetryIn(Duration::from_secs(1)));
        assert_eq!(restarts.on_capture_end(false, early), AfterExit::RetryIn(Duration::from_secs(2)));
    }

    #[test]
    fn a_window_capture_that_keeps_ending_at_once_falls_back_to_monitor_capture() {
        let mut restarts = VideoRestarts::default();
        let early = Duration::from_millis(500);
        assert_eq!(restarts.on_capture_end(true, early), AfterExit::RetryIn(Duration::from_secs(1)));
        assert_eq!(restarts.on_capture_end(true, early), AfterExit::FallBackToMonitor);
        assert_eq!(restarts, VideoRestarts::default());
    }

    #[test]
    fn a_long_outage_logs_its_first_tries_then_every_30_s() {
        let t0 = Instant::now();
        let s = Duration::from_secs;
        for tries in 1..=CAPTURE_LOGGED_TRIES {
            assert!(log_capture_end(tries, Some(t0), t0), "{tries}");
        }
        let after = CAPTURE_LOGGED_TRIES + 1;
        assert!(!log_capture_end(after, Some(t0), t0 + s(29)));
        assert!(log_capture_end(after, Some(t0), t0 + s(30)));
        assert!(log_capture_end(after, None, t0));
    }

    #[test]
    fn video_counts_as_interrupted_once_down_for_the_stale_age() {
        let t0 = Instant::now();
        assert!(!interrupted(None, t0));
        assert!(!interrupted(Some(t0), t0 + STALE_AFTER - Duration::from_millis(1)));
        assert!(interrupted(Some(t0), t0 + STALE_AFTER));
    }

    #[test]
    fn a_device_removed_with_an_encoder_error_is_the_encoders_failure() {
        // A repeatable AMF fault that removes the device also makes the capture fail: the
        // encoder's chain (and its CPU fallback) applies, not the capture's endless retries.
        let removed = "ffmpeg exited with code -1: \
            [vost#0:0/h264_amf @ 0] Error submitting video frame to the encoder\n\
            [Parsed_ddagrab_0 @ 0] AcquireNextFrame failed: 887a0005\n\
            [in#0/lavfi @ 0] Error during demuxing: Generic error in an external library\n\
            frame= 1812 fps= 60 q=-0.0 size=    2048KiB";
        assert!(!capture_ended(removed));
        assert_eq!(actions(false, &[removed; 4]), ordinary_chain());
        // Without an encoder error (a driver reset seen by the capture alone), and a lost
        // duplication with or without one, it stays a capture ending.
        let capture_only = "ffmpeg exited with code -1: [Parsed_ddagrab_0 @ 0] AcquireNextFrame failed: 887a0007";
        assert!(capture_ended(capture_only));
        assert!(capture_ended(DDA_ACCESS_LOST));
    }

    #[test]
    fn only_exit_code_0_is_a_clean_end() {
        assert!(clean_exit("ffmpeg exited with code 0"));
        assert!(clean_exit(FIELD_REPORT_EXIT_0));
        for message in ["ffmpeg exited with code 01: x", "ffmpeg exited with code -22: x", "ffmpeg exited", AMF_NOTHING_ENCODED] {
            assert!(!clean_exit(message), "{message}");
        }
        // A clean end is no pipeline failure, even with nothing encoded.
        let nothing = format!("{FIELD_REPORT_EXIT_0}\nframe=    0 fps=0.0 q=0.0");
        assert!(!pipeline_failed(&VideoEncoder::Amf, Duration::from_millis(800), &nothing));
    }


    /// A capture that died before its first frame, with NVENC: the encoder was never opened
    /// ("before EOF"), and the encoder task's end lines follow from that.
    const NVENC_INPUT_ENDED: &str = "ffmpeg exited with code -22: \
        [vost#0:0/h264_nvenc @ 0] [enc:h264_nvenc @ 0] Could not open encoder before EOF\n\
        [vost#0:0/h264_nvenc @ 0] Task finished with error: Invalid argument\n\
        [vost#0:0/h264_nvenc @ 0] Terminating thread with error: Invalid argument\n\
        [out#0/segment @ 0] Nothing was written into output file, because at least one of its streams received no packets.\n\
        frame=    0 fps=0.0 q=0.0 Lsize=N/A time=N/A bitrate=N/A speed=N/A elapsed=0:00:00.40";
    /// Zero frames, but no line from the encoder or its filters says why.
    const UNKNOWN_NOTHING_ENCODED: &str = "ffmpeg exited with code -1: something unforeseen happened\n\
        [out#0/segment @ 0] Output file is empty, nothing was encoded\n\
        frame=    0 fps=0.0 q=0.0 Lsize=N/A time=N/A bitrate=N/A speed=N/A elapsed=0:00:00.70\n\
        Conversion failed!";

    #[test]
    fn zero_frames_without_an_error_from_the_encoder_or_its_filters_take_the_1_1_2_route() {
        let early = Duration::from_millis(800);
        for message in [NVENC_INPUT_ENDED, UNKNOWN_NOTHING_ENCODED] {
            assert!(!pipeline_failed(&VideoEncoder::Nvenc, early, message), "{message}");
            assert_eq!(actions(false, &[message; 4]), ordinary_chain(), "{message}");
        }
    }

    #[test]
    fn an_error_from_the_encoder_or_its_filters_names_the_pipeline() {
        // The field report: the encoder's own task ended with an error, no capture error.
        assert!(pipeline_error(AMF_NOTHING_ENCODED));
        // Opening the encoder failed (also with "before EOF" afterwards).
        let init = "[h264_amf @ 0] encoder->Init() failed with error 4\n\
            [vost#0:0/h264_amf @ 0] Could not open encoder before EOF";
        assert!(pipeline_error(init));
        // The path's filters failed.
        for line in [
            "[Parsed_vpp_amf_3 @ 0] Failed to configure output pad on Parsed_vpp_amf_3",
            "Impossible to convert between the formats supported by the filter 'Parsed_fps_2' and the filter 'auto_scale_1'",
            "[vf#0:0 @ 0] Error reinitializing filters!",
            "[Parsed_hwmap_1 @ 0] Failed to map frame: -40",
            "[vost#0:0 @ 0] Unknown encoder 'x'",
        ] {
            assert!(pipeline_error(&format!("{line}\n[vost#0:0/h264_amf @ 0] Could not open encoder before EOF")), "{line}");
        }
        // Not: the input ended, and lines that only follow from that; unknown text.
        assert!(!pipeline_error(NVENC_INPUT_ENDED));
        assert!(!pipeline_error(UNKNOWN_NOTHING_ENCODED));
    }

    #[test]
    fn two_runs_that_encoded_nothing_in_a_row_step_down() {
        assert_eq!(
            actions(false, &[AMF_NOTHING_ENCODED, AMF_NOTHING_ENCODED]),
            [OnExit::RetryPath, OnExit::StepDown]
        );
    }

    #[test]
    fn a_window_that_closes_between_two_pipeline_failures_changes_nothing() {
        assert_eq!(
            actions(false, &[AMF_NOTHING_ENCODED, WINDOW_GONE, AMF_NOTHING_ENCODED]),
            [
                OnExit::RetryPath,
                OnExit::CaptureEnded(AfterExit::RetryIn(Duration::from_secs(1))),
                OnExit::RetryPath
            ]
        );
    }

    #[test]
    fn an_encoder_open_error_after_a_path_step_is_the_paths_failure() {
        let init = "ffmpeg exited with code -1: [h264_amf @ 0] encoder->Init() failed with error 4\n\
            [vost#0:0/h264_amf @ 0] Could not open encoder before EOF\n\
            frame=    0 fps=0.0 q=0.0 Lsize=N/A time=N/A bitrate=N/A speed=N/A";
        // On the chosen path it may be the quality mode: constant bitrate is tried first.
        assert_eq!(actions(false, &[init]), [OnExit::ConstantBitrate]);
        // After a path step it is the path's: the mode stays.
        assert_eq!(actions(true, &[init, init]), [OnExit::RetryPath, OnExit::StepDown]);
    }

    #[test]
    fn a_step_records_in_the_mode_the_session_began_with_and_the_cpu_encoder_in_its_own() {
        use RateControl::{Constant, Quality};
        // A constant-bitrate switch on the failed path was never proven: it is undone.
        assert_eq!(step_mode(&VideoEncoder::Amf, Quality, false), Quality);
        // Proven in this app run: kept.
        assert_eq!(step_mode(&VideoEncoder::Amf, Quality, true), Constant);
        assert_eq!(step_mode(&VideoEncoder::Nvenc, Constant, false), Constant);
        // Encoders without a quality mode record with constant bitrate.
        assert_eq!(step_mode(&VideoEncoder::Cpu, Quality, false), Constant);
        assert_eq!(step_mode(&VideoEncoder::Qsv, Quality, false), Constant);
    }

    type Calls = Arc<Mutex<Vec<Choice>>>;

    /// A [`RememberChoice`] that records what it writes and probes; its probe answers `probe`.
    fn remember_spy(probe: std::result::Result<(), String>) -> (RememberChoice, Calls, Calls) {
        let (writes, probes): (Calls, Calls) = Default::default();
        let (w, p) = (writes.clone(), probes.clone());
        let remember = RememberChoice {
            write: Arc::new(move |c: &Choice| lock(&w).push(c.clone())),
            probe: Arc::new(move |c: &Choice| {
                lock(&p).push(c.clone());
                probe.clone()
            }),
            retired: Arc::default(),
        };
        (remember, writes, probes)
    }

    #[test]
    fn a_cpu_step_is_remembered_only_on_a_definite_failure_of_the_hardware_probe() {
        use {InputPath::*, RateControl::*, VideoEncoder::*};
        let trial = StepTrial::Remember { from: choice(Nvenc, Direct, Quality) };
        let cpu = choice(Cpu, Download, Constant);
        // Every outcome but a definite failure keeps the CPU for this run only.
        for outcome in [
            Ok(()),
            Err("exit code -22; [h264_nvenc @ 0] OpenEncodeSessionEx failed: incompatible client key (21)".to_string()),
            Err("exit code -22; [h264_nvenc @ 0] OpenEncodeSessionEx failed: out of memory (10)".to_string()),
            Err("exit code -5; [h264_qsv @ 0] Error during encoding: device lost (-17)".to_string()),
            Err("no result within 10 s; no exit code; no output".to_string()),
            Err("cancelled".to_string()),
            Err("exit code -22; [h264_nvenc @ 0] InitializeEncoder failed: invalid param (8) | Error while opening encoder".to_string()),
            Err("could not start ffmpeg: ffmpeg error: cannot start C:\\x\\ffmpeg.exe".to_string()),
        ] {
            let (remember, writes, probes) = remember_spy(outcome.clone());
            persist_step(&trial, Some(&remember), &cpu).unwrap().join().unwrap();
            assert_eq!(*lock(&probes), [choice(Nvenc, Download, Quality)], "{outcome:?}");
            assert!(lock(&writes).is_empty(), "{outcome:?}");
        }
        // A definite failure of the encoder on the download path: remembered.
        let failed = "exit code -1; [vost#0:0/h264_nvenc @ 0] Task finished with error: Function not implemented";
        let (remember, writes, _) = remember_spy(Err(failed.into()));
        persist_step(&trial, Some(&remember), &cpu).unwrap().join().unwrap();
        assert_eq!(*lock(&writes), std::slice::from_ref(&cpu));
    }

    #[test]
    fn a_step_of_a_retired_encoder_choice_writes_nothing() {
        // The user switched FFmpeg (or the cache key changed) after the step began.
        use {InputPath::*, RateControl::*, VideoEncoder::*};
        let (remember, writes, _) = remember_spy(Err("exit code -1; fails".into()));
        remember.retired.store(true, Ordering::SeqCst);
        let trial = StepTrial::Remember { from: choice(Amf, Direct, Quality) };
        assert!(persist_step(&trial, Some(&remember), &choice(Amf, Download, Quality)).is_none());
        persist_step(&trial, Some(&remember), &choice(Cpu, Download, Constant)).unwrap().join().unwrap();
        assert!(lock(&writes).is_empty());
    }

    /// A segment list holding `text`.
    fn list_with(dir: &Path, text: &str) -> PathBuf {
        let list = dir.join("video-000000.csv");
        std::fs::write(&list, text).unwrap();
        list
    }

    #[test]
    fn a_step_is_proven_by_3_s_and_one_closed_segment() {
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("none.csv");
        let partial = list_with(dir.path(), "v_000000.ts,0.000000,1.0");
        let ms = Duration::from_millis;
        assert!(!recorded(ms(3000), &missing));
        assert!(!recorded(ms(3000), &partial), "an unfinished line is no closed segment");
        let closed = list_with(dir.path(), "v_000000.ts,0.000000,1.000000\n");
        assert!(!recorded(ms(2900), &closed));
        assert!(recorded(ms(3000), &closed));
    }

    #[test]
    fn a_stopped_run_that_produced_output_ends_a_series_of_pipeline_failures() {
        let dir = tempfile::tempdir().unwrap();
        let empty = dir.path().join("none.csv");
        let closed = list_with(dir.path(), "v_000000.ts,0.000000,1.000000\n");
        assert!(!produced_output(Duration::from_millis(800), &empty));
        assert!(produced_output(Duration::from_millis(800), &closed));
        assert!(produced_output(PIPELINE_FAILURE_WINDOW, &empty));
    }

    fn choice(encoder: VideoEncoder, path: InputPath, mode: RateControl) -> Choice {
        Choice { encoder, path, mode }
    }

    #[test]
    fn a_proven_step_to_another_path_is_remembered_at_once() {
        use {InputPath::*, RateControl::*, VideoEncoder::*};
        let (remember, writes, probes) = remember_spy(Ok(()));
        let trial = StepTrial::Remember { from: choice(Amf, Direct, Quality) };
        assert!(persist_step(&trial, Some(&remember), &choice(Amf, Download, Quality)).is_none());
        assert_eq!(*lock(&writes), [choice(Amf, Download, Quality)]);
        assert!(lock(&probes).is_empty());
    }

    #[test]
    fn a_step_to_the_cpu_encoder_is_remembered_only_if_the_hardware_download_probe_fails_too() {
        use {InputPath::*, RateControl::*, VideoEncoder::*};
        let trial = StepTrial::Remember { from: choice(Nvenc, Download, Quality) };
        let cpu = choice(Cpu, Download, Constant);
        // The encoder itself fails now: the CPU encoder is remembered, in its own mode.
        let (remember, writes, probes) = remember_spy(Err("exit code -1; no device".into()));
        persist_step(&trial, Some(&remember), &cpu).unwrap().join().unwrap();
        assert_eq!(*lock(&probes), [choice(Nvenc, Download, Quality)]);
        assert_eq!(*lock(&writes), std::slice::from_ref(&cpu));
        // The encoder works now: what failed may pass, so the CPU is for this app run only.
        let (remember, writes, probes) = remember_spy(Ok(()));
        persist_step(&trial, Some(&remember), &cpu).unwrap().join().unwrap();
        assert_eq!(lock(&probes).len(), 1);
        assert!(lock(&writes).is_empty());
    }

    #[test]
    fn a_fallback_for_this_run_only_never_remembers_or_probes() {
        use {InputPath::*, RateControl::*, VideoEncoder::*};
        let (remember, writes, probes) = remember_spy(Err("fails".into()));
        assert!(persist_step(&StepTrial::ThisRun, Some(&remember), &choice(Cpu, Download, Constant)).is_none());
        assert!(lock(&writes).is_empty() && lock(&probes).is_empty());
        // Without a cache to write (unknown driver, tests) nothing happens either.
        let trial = StepTrial::Remember { from: choice(Amf, Direct, Quality) };
        assert!(persist_step(&trial, None, &choice(Amf, Download, Quality)).is_none());
    }

    #[test]
    fn each_video_run_gets_its_own_list() {
        let mut args: Vec<String> = [
            "-segment_list",
            r"C:\b\video.csv",
            "-segment_start_number",
            "7",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        set_segment_list(&mut args, &Path::new(r"C:\b").join(video_list_name(7)));
        assert_eq!(args[1], r"C:\b\video-000007.csv");
    }

    #[test]
    fn test_source_keeps_epoch_keyframes_and_segments() {
        use crate::types::{BitratePreset, CaptureMode};
        let spec = VideoSpec {
            mode: CaptureMode::Window,
            target: CaptureTarget {
                pid: 1,
                hwnd: 2,
                monitor_index: 0,
                exe: PathBuf::from("g.exe"),
                width: 1920,
                height: 1080,
            },
            encoder: VideoEncoder::Nvenc,
            fps: 30,
            max_height: 1440,
            bitrate: BitratePreset::Medium,
            rate_control: RateControl::Quality,
            path: InputPath::Direct,
            epoch: 1_797_000_000,
            buffer_dir: PathBuf::from(r"C:\b"),
            start_number: 4,
            pointer: false,
        };
        let args = test_source_args(video_args(&spec), 30, TestCodec::Works);
        let joined = args.join(" ");
        assert!(
            joined.contains(
                "-itsoffset -1797000000 -f lavfi -i testsrc=size=320x240:rate=30,realtime"
            ),
            "{joined}"
        );
        assert!(
            joined.contains("-vf fps=30 -c:v mpeg2video -g 30 -b:v 2000k -force_key_frames"),
            "{joined}"
        );
        assert!(joined.contains("-segment_start_number 4"));
        assert!(!joined.contains("nvenc") && !joined.contains("gfxcapture"));
    }
}
