//! The built-in clip editor: edit model, preview media, drafts and export.
//!
//! [`Editor`] is the state the commands share: where the preview cache and the drafts
//! live, per-clip locks for preparing and removing preview media, and the one export that
//! may run at a time with its cancel flag. The app wires it to the library and the webview
//! (see `app.rs`).

pub mod draft;
pub mod export;
pub mod graph;
pub mod media;
pub mod model;
pub mod probe;
pub mod progress;
pub mod run;
#[cfg(test)]
pub(crate) mod samples;
#[cfg(test)]
mod export_tests;
#[cfg(test)]
mod media_tests;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use serde::Serialize;

use crate::error::{AppError, Result};
use crate::types::Clip;
use draft::Drafts;
use export::{RenderJob, Rendered};
use graph::EncoderChoice;
use media::EditorMedia;
use model::{ClipFacts, EditProject};

/// Event with an export's progress: [`ExportProgress`].
pub const EXPORT_PROGRESS_EVENT: &str = "editor-export-progress";
/// At most one progress event per this long (the last one always goes).
const PROGRESS_PERIOD: Duration = Duration::from_millis(200);
/// The error message when an export is asked for while one runs.
pub const BUSY_MESSAGE: &str = "another export is still running";

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportProgress {
    pub clip_id: i64,
    /// 0..=1; 1 once the result is verified.
    pub fraction: f64,
    pub eta_s: Option<f64>,
}

pub struct Editor {
    cache_root: PathBuf,
    drafts: Drafts,
    /// One lock per clip id: preparing and removing its preview media never overlap, and
    /// concurrent opens of one clip do the work once.
    clip_locks: Mutex<HashMap<i64, Arc<Mutex<()>>>>,
    exporting: AtomicBool,
    cancel: AtomicBool,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|p| p.into_inner())
}

/// Clears `exporting` when the export ends, however it ends.
struct Exporting<'a>(&'a AtomicBool);

impl Drop for Exporting<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

impl Editor {
    /// The editor's files under the app's data folder: `editor-cache/` (preview media and
    /// the export's filter-graph files; disposable) and `editor-drafts/`.
    pub fn new(data_dir: &Path) -> Self {
        Editor {
            cache_root: data_dir.join("editor-cache"),
            drafts: Drafts::new(data_dir.join("editor-drafts")),
            clip_locks: Mutex::new(HashMap::new()),
            exporting: AtomicBool::new(false),
            cancel: AtomicBool::new(false),
        }
    }

    /// The preview cache: the only editor folder the webview may read.
    pub fn cache_root(&self) -> &Path {
        &self.cache_root
    }

    /// Clears the preview cache (at startup, before any editor opens).
    pub fn sweep_cache(&self) {
        media::sweep(&self.cache_root);
    }

    fn clip_lock(&self, clip_id: i64) -> Arc<Mutex<()>> {
        lock(&self.clip_locks).entry(clip_id).or_default().clone()
    }

    /// The clip's preview media (made now or cached) and its draft, if the draft still fits
    /// the clip; a draft that no longer fits is removed.
    pub fn open(&self, ffmpeg: &Path, clip: &Clip) -> Result<EditorMedia> {
        let clip_lock = self.clip_lock(clip.id);
        let _clip = lock(&clip_lock);
        let mut media = media::prepare(ffmpeg, clip, &self.cache_root)?;
        media.project = self.fitting_draft(&media);
        Ok(media)
    }

    fn fitting_draft(&self, media: &EditorMedia) -> Option<EditProject> {
        let draft = self.drafts.load(media.clip_id)?;
        let facts = ClipFacts {
            clip_id: media.clip_id,
            duration_s: media.duration_s,
            tracks: media.tracks.iter().map(|t| t.index).collect(),
        };
        match model::validate(&draft, &facts) {
            Ok(project) => Some(project),
            Err(why) => {
                crate::applog::info(&format!(
                    "editor: draft of clip {} dropped, it no longer fits the clip: {why}",
                    media.clip_id
                ));
                self.drafts.discard(media.clip_id);
                None
            }
        }
    }

    /// The editor closed: its preview media goes (the draft stays).
    pub fn close(&self, clip_id: i64) {
        let clip_lock = self.clip_lock(clip_id);
        let _clip = lock(&clip_lock);
        media::remove_clip(&self.cache_root, clip_id);
    }

    pub fn save_draft(&self, project: &EditProject) -> Result<()> {
        self.drafts.save(project)
    }

    pub fn discard_draft(&self, clip_id: i64) {
        self.drafts.discard(clip_id);
    }

    /// The clip left the library: its draft and preview media go.
    pub fn clip_deleted(&self, clip_id: i64) {
        self.drafts.discard(clip_id);
        self.close(clip_id);
    }

    /// Renders `project` of `clip` and hands the verified result to `finish` (which puts it
    /// in the library); removes the draft once that succeeded. One export at a time: while
    /// one runs, another is refused with [`BUSY_MESSAGE`]. `emit` gets progress at most
    /// every 200 ms, and always the final 1.
    pub fn export(
        &self,
        ffmpeg: &Path,
        clip: &Clip,
        project: &EditProject,
        encoder: EncoderChoice,
        emit: &dyn Fn(ExportProgress),
        finish: impl FnOnce(Rendered) -> Result<Clip>,
    ) -> Result<Clip> {
        if self.exporting.swap(true, Ordering::SeqCst) {
            return Err(AppError::InvalidInput(BUSY_MESSAGE.into()));
        }
        let _exporting = Exporting(&self.exporting);
        self.cancel.store(false, Ordering::SeqCst);
        let mut throttle = progress::Throttle::new(PROGRESS_PERIOD);
        let mut on_progress = |fraction: f64, eta_s: Option<f64>| {
            if throttle.ready(Instant::now(), fraction >= 1.0) {
                emit(ExportProgress { clip_id: clip.id, fraction, eta_s });
            }
        };
        let rendered = export::render(
            RenderJob {
                ffmpeg,
                clip,
                project,
                encoder,
                work_dir: &self.cache_root.join("export"),
                cancel: &self.cancel,
            },
            &mut on_progress,
        )?;
        if self.cancel.load(Ordering::SeqCst) {
            return Err(AppError::InvalidInput(export::CANCELLED_MESSAGE.into()));
        }
        let saved = finish(rendered)?;
        self.drafts.discard(clip.id);
        Ok(saved)
    }

    /// Stops the running export, if any (its temporary file is removed); the export
    /// returns the cancelled error. A cancel after the render finished is too late and
    /// does nothing.
    pub fn cancel_export(&self) {
        if self.exporting.load(Ordering::SeqCst) {
            self.cancel.store(true, Ordering::SeqCst);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editor::model::tests::{project, seg};

    #[test]
    fn progress_serialises_as_the_contract_says() {
        let p = ExportProgress { clip_id: 4, fraction: 0.5, eta_s: None };
        assert_eq!(
            serde_json::to_value(&p).unwrap(),
            serde_json::json!({ "clipId": 4, "fraction": 0.5, "etaS": null })
        );
    }

    #[test]
    fn a_second_export_is_refused_while_one_runs() {
        let dir = tempfile::tempdir().unwrap();
        let editor = Editor::new(dir.path());
        let _running = editor.exporting.swap(true, Ordering::SeqCst);
        let clip = clip_stub();
        let err = editor
            .export(
                Path::new("ffmpeg.exe"),
                &clip,
                &project(vec![seg(0.0, 1.0, 1.0)]),
                cpu(),
                &|_| {},
                |_| unreachable!(),
            )
            .unwrap_err();
        assert!(matches!(err, AppError::InvalidInput(m) if m == BUSY_MESSAGE));
        assert!(editor.exporting.load(Ordering::SeqCst), "the running one still owns the flag");
    }

    #[test]
    fn a_failed_export_frees_the_slot_and_keeps_the_draft() {
        let dir = tempfile::tempdir().unwrap();
        let editor = Editor::new(dir.path());
        let p = project(vec![seg(0.0, 1.0, 1.0)]);
        editor.save_draft(&p).unwrap();
        // No such ffmpeg: the probe fails.
        let err = editor.export(
            &dir.path().join("no-ffmpeg.exe"),
            &clip_stub(),
            &p,
            cpu(),
            &|_| {},
            |_| unreachable!(),
        );
        assert!(err.is_err());
        assert!(!editor.exporting.load(Ordering::SeqCst));
        assert_eq!(editor.drafts.load(7), Some(p));
    }

    #[test]
    fn cancel_does_nothing_when_no_export_runs() {
        let dir = tempfile::tempdir().unwrap();
        let editor = Editor::new(dir.path());
        editor.cancel_export();
        assert!(!editor.cancel.load(Ordering::SeqCst));
    }

    #[test]
    fn deleting_a_clip_removes_its_draft_and_cache() {
        let dir = tempfile::tempdir().unwrap();
        let editor = Editor::new(dir.path());
        editor.save_draft(&project(vec![seg(0.0, 1.0, 1.0)])).unwrap();
        std::fs::create_dir_all(editor.cache_root().join("7-abc")).unwrap();
        std::fs::create_dir_all(editor.cache_root().join("8-abc")).unwrap();
        editor.clip_deleted(7);
        assert_eq!(editor.drafts.load(7), None);
        assert!(!editor.cache_root().join("7-abc").exists());
        assert!(editor.cache_root().join("8-abc").exists());
        editor.sweep_cache();
        assert!(!editor.cache_root().exists());
    }

    fn cpu() -> EncoderChoice {
        EncoderChoice {
            encoder: crate::types::VideoEncoder::Cpu,
            rate_control: crate::encoder::RateControl::Constant,
            bitrate: crate::types::BitratePreset::Medium,
        }
    }

    fn clip_stub() -> Clip {
        Clip {
            id: 7,
            path: PathBuf::from(r"C:\nowhere\clip.mp4"),
            game_id: "folder:x".into(),
            game_name: "X".into(),
            name: "clip".into(),
            created_at: 0,
            duration_ms: 1000,
            size_bytes: 0,
            thumbnail_path: None,
            tags: vec![],
            tracks: vec![],
        }
    }
}
