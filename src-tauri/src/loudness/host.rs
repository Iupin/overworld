//! The queue's link to the app: jobs run against the app's library, FFmpeg and gates, and
//! the queue's events go to the main window.

use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::sync::MutexGuard;

use tauri::{AppHandle, Emitter, Manager};

use super::job::{self, JobTools, Outcome, Request};
use super::queue::{Queue, Runner};
use super::{FfmpegTools, Tools};
use crate::app::{self, AppState};
use crate::editor::probe::Probed;
use crate::editor::Editor;
use crate::error::Result;
use crate::ffmpeg::Lease;
use crate::library::Library;
use crate::recorder::child::RunOutput;
use crate::types::{events, Clip, ClipLoudnessEvent, LoudnessPhase};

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
    fn run(&self, req: &Request, cancel: &AtomicBool) -> Outcome {
        let Ok(state) = app::state(&self.app) else {
            return Outcome::Deferred("the app is still starting".into());
        };
        job::run(&AppHost { app: &self.app, state: &state }, req, cancel)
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
        if !released && queue(self.app).is_some_and(|q| q.is_open(clip.id)) {
            return Some(OPEN.into());
        }
        None
    }

    fn tools(&self) -> Result<Box<dyn JobTools + '_>> {
        Ok(Box::new(LeasedTools(crate::ffmpeg::acquire(self.app)?)))
    }

    fn gate(&self) -> Option<MutexGuard<'_, ()>> {
        crate::trim::library_gate(self.state.library_gate(), crate::trim::GATE_WAIT).ok()
    }
}

/// The job's tools on FFmpeg held for the job (it is not replaced meanwhile).
struct LeasedTools(Lease);

impl LeasedTools {
    fn tools(&self) -> FfmpegTools<'_> {
        FfmpegTools { ffmpeg: &self.0.path, background: true }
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
    fn replace(&self, temp: &Path, clip: &Path) -> std::io::Result<()> {
        crate::trim::replace_file(temp, clip)
    }
}
