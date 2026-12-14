//! The queue's link to the app: jobs run against the app's library, FFmpeg and gates, and
//! the queue's events go to the main window.

use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::sync::MutexGuard;

use tauri::{AppHandle, Emitter, Manager};

use super::job::{self, Deferral, JobTools, Kept, Outcome, Request, WaitKind};
use super::queue::{Queue, Runner};
use super::{FfmpegTools, Tools};
use crate::app::{self, AppState};
use crate::editor::probe::Probed;
use crate::editor::Editor;
use crate::error::Result;
use crate::ffmpeg::Lease;
use crate::library::Library;
use crate::recorder::child::RunOutput;
use crate::types::{events, Clip, ClipLoudnessEvent, LoudnessPhase, RecorderStatus};

/// Why a clip waits, for the log.
pub const MOVING: &str = "the clips folder is being moved";
pub const EXPORTING: &str = "the clip is being exported";
pub const OPEN: &str = "the clip is open in the player";

/// Starts the queue for `app` (managed as state by the caller).
pub fn start(app: &AppHandle) -> Queue {
    Queue::start(std::sync::Arc::new(AppRunner { app: app.clone() }))
}

/// The managed queue, once the app has set it up.
pub fn queue(app: &AppHandle) -> Option<tauri::State<'_, Queue>> {
    app.try_state::<Queue>()
}

struct AppRunner {
    app: AppHandle,
}

impl Runner for AppRunner {
    fn run(&self, req: &Request, kept: Option<Kept>, cancel: &AtomicBool) -> Outcome {
        let Ok(state) = app::state(&self.app) else {
            return Outcome::Deferred(Deferral { kept, ..Deferral::new(WaitKind::Busy, "the app is still starting") });
        };
        job::run(&AppHost { app: &self.app, state: &state }, req, kept, cancel)
    }

    fn event(&self, event: ClipLoudnessEvent) {
        if event.phase == LoudnessPhase::Done {
            let _ = self.app.emit(events::LIBRARY_CHANGED, ());
        }
        let _ = self.app.emit_to("main", events::CLIP_LOUDNESS, event);
    }
}

struct AppHost<'a> {
    app: &'a AppHandle,
    state: &'a AppState,
}

impl job::Host for AppHost<'_> {
    fn library(&self) -> &Library {
        &self.state.library
    }

    fn busy(&self, clip: &Clip, released: bool) -> Option<String> {
        if self.state.is_moving() {
            return Some(MOVING.into());
        }
        if self.app.try_state::<Editor>().is_some_and(|e| e.is_exporting(clip.id)) {
            return Some(EXPORTING.into());
        }
        // The release counts only while the player has not taken the file back meanwhile.
        let queue = queue(self.app);
        let released = released && queue.as_ref().is_none_or(|q| q.is_released(clip.id));
        if !released && queue.is_some_and(|q| q.is_open(clip.id)) {
            return Some(OPEN.into());
        }
        None
    }

    fn setting_on(&self) -> bool {
        self.state.settings().normalise_loudness
    }

    fn free_space(&self, dir: &Path) -> Option<u64> {
        crate::ffmpeg::store::free_space(dir)
    }

    fn tools(&self) -> Result<Box<dyn JobTools + '_>> {
        // Low CPU and I/O priority only while the recorder runs or is paused with the game
        // still running (its buffer and the game come first); otherwise normal, so the job is
        // done in seconds. Chosen once per job (N8: a recording that starts during a job of a
        // few seconds does not lower it).
        let recording = matches!(self.state.engine.status(), RecorderStatus::Buffering { .. } | RecorderStatus::Paused { .. });
        Ok(Box::new(LeasedTools { lease: crate::ffmpeg::acquire(self.app)?, background: recording }))
    }

    fn gate(&self) -> Option<MutexGuard<'_, ()>> {
        crate::trim::library_gate(self.state.library_gate(), crate::trim::GATE_WAIT).ok()
    }
}

/// The job's tools on FFmpeg held for the job (it is not replaced meanwhile), at low priority
/// when `background`.
struct LeasedTools {
    lease: Lease,
    background: bool,
}

impl LeasedTools {
    fn tools(&self) -> FfmpegTools<'_> {
        FfmpegTools { ffmpeg: &self.lease.path, background: self.background }
    }
}

impl Tools for LeasedTools {
    fn probe(&self, file: &Path) -> Result<Probed> {
        self.tools().probe(file)
    }

    fn run(&self, args: &[String], cancel: &AtomicBool) -> Result<RunOutput> {
        self.tools().run(args, cancel)
    }
}

impl JobTools for LeasedTools {
    fn replaceable(&self, clip: &Path) -> std::io::Result<()> {
        job::wait_replaceable(clip, job::REPLACEABLE_WAIT)
    }

    fn flush(&self, temp: &Path) -> std::io::Result<()> {
        job::flush_file(temp)
    }

    fn replace(&self, temp: &Path, clip: &Path) -> std::io::Result<()> {
        crate::trim::replace_file(temp, clip)
    }
}
