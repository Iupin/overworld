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
pub const BUSY_MESSAGE: &str = "[export-busy] Wait for another export to finish first.";
/// The error message when an export is asked for while the clips folder is being moved.
pub const MOVE_RUNNING_MESSAGE: &str =
    "[export-folder-moving] The clips folder is being moved. Export when the move has finished.";
/// The error message for a change to a clip that is being exported (rename, delete, mix).
pub const CLIP_EXPORTING_MESSAGE: &str =
    "[export-in-progress] This clip is being exported. Try again when the export has finished.";
/// The error message for a clips-folder move while an export runs.
pub const MOVE_WHILE_EXPORTING_MESSAGE: &str =
    "[export-in-progress] A clip is being exported. Move the clips folder when the export has finished.";

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportProgress {
    pub clip_id: i64,
    /// 0..=1; 1 once the result is verified.
    pub fraction: f64,
    pub eta_s: Option<f64>,
    /// The export's last phase runs: the render's mix is being brought to the clip loudness
    /// target (see `app::editor_export`).
    pub normalising: bool,
}

pub struct Editor {
    cache_root: PathBuf,
    drafts: Drafts,
    /// One lock per clip id: preparing and removing its preview media never overlap, and
    /// concurrent opens of one clip do the work once.
    clip_locks: Mutex<HashMap<i64, Arc<Mutex<()>>>>,
    exporting: AtomicBool,
    /// The clip being exported, while an export runs.
    exporting_clip: Mutex<Option<i64>>,
    /// Raised to stop the running export (read by the render and the finishing waits).
    cancel: AtomicBool,
    /// The ticket the last cancel was asked for. Lock order: `asked`, then `running`.
    asked: Mutex<Option<u64>>,
    /// The running export's ticket.
    running: Mutex<Option<u64>>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|p| p.into_inner())
}

/// Clears `exporting` (and the clip being exported) when the export ends, however it ends.
struct Exporting<'a>(&'a Editor);

impl Drop for Exporting<'_> {
    fn drop(&mut self) {
        *lock(&self.0.exporting_clip) = None;
        *lock(&self.0.running) = None;
        self.0.exporting.store(false, Ordering::SeqCst);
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
            exporting_clip: Mutex::new(None),
            cancel: AtomicBool::new(false),
            asked: Mutex::new(None),
            running: Mutex::new(None),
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

    /// Whether the clip has a readable draft (a quick trim discards it, so the UI asks first).
    pub fn has_draft(&self, clip_id: i64) -> bool {
        self.drafts.load(clip_id).is_some()
    }

    /// Removes drafts of clips that are no longer in the library (e.g. dropped by a rescan).
    pub fn prune_drafts(&self, exists: impl Fn(i64) -> bool) {
        self.drafts.prune(exists);
    }

    /// The clip left the library: its draft and preview media go.
    pub fn clip_deleted(&self, clip_id: i64) {
        self.drafts.discard(clip_id);
        self.close(clip_id);
    }

    /// Starts the export with `ticket` (refused with [`BUSY_MESSAGE`] while one runs): it is
    /// the running one, cancelled from the outset if a cancel for its ticket came first.
    fn begin(&self, ticket: u64, clip_id: i64) -> Result<Exporting<'_>> {
        if self.exporting.swap(true, Ordering::SeqCst) {
            return Err(AppError::InvalidInput(BUSY_MESSAGE.into()));
        }
        let exporting = Exporting(self);
        *lock(&self.exporting_clip) = Some(clip_id);
        let asked = lock(&self.asked);
        *lock(&self.running) = Some(ticket);
        self.cancel.store(*asked == Some(ticket), Ordering::SeqCst);
        Ok(exporting)
    }

    /// Renders `project` of `clip` and hands the verified result to `finish` (which puts it
    /// in the library); removes the draft once that succeeded. One export at a time: while
    /// one runs, another is refused with [`BUSY_MESSAGE`]. `ticket` names this export for
    /// [`Editor::cancel_export`] (the caller makes it unique per export). `emit` gets
    /// progress at most every 200 ms, and always the final 1.
    #[allow(clippy::too_many_arguments)]
    pub fn export(
        &self,
        ticket: u64,
        ffmpeg: &Path,
        clip: &Clip,
        project: &EditProject,
        encoder: EncoderChoice,
        emit: &dyn Fn(ExportProgress),
        finish: impl FnOnce(Rendered) -> Result<Clip>,
    ) -> Result<Clip> {
        let _exporting = self.begin(ticket, clip.id)?;
        if self.cancel_requested() {
            return Err(AppError::InvalidInput(export::CANCELLED_MESSAGE.into()));
        }
        let mut throttle = progress::Throttle::new(PROGRESS_PERIOD);
        let mut on_progress = |fraction: f64, eta_s: Option<f64>| {
            if throttle.ready(Instant::now(), fraction >= 1.0) {
                emit(ExportProgress { clip_id: clip.id, fraction, eta_s, normalising: false });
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
        self.finished(clip.id, finish(rendered))
    }

    /// The draft goes once the edit is saved: on success, and also when it was kept as a
    /// new clip (the original stays, but the edit exists).
    fn finished(&self, clip_id: i64, result: Result<Clip>) -> Result<Clip> {
        match &result {
            Ok(_) => self.drafts.discard(clip_id),
            Err(e) if e.message().starts_with(export::KEPT_AS_NEW_PREFIX) => self.drafts.discard(clip_id),
            Err(_) => {}
        }
        result
    }

    /// Whether the running export was asked to stop (for waits outside the render).
    pub fn cancel_requested(&self) -> bool {
        self.cancel.load(Ordering::SeqCst)
    }

    /// The running export's cancel flag (for work on its render outside the render, e.g.
    /// normalising its mix).
    pub fn cancel_flag(&self) -> &AtomicBool {
        &self.cancel
    }

    /// Whether `clip_id` is being exported (its file is open and will be replaced or
    /// copied: renames, deletes and mix changes wait).
    pub fn is_exporting(&self, clip_id: i64) -> bool {
        *lock(&self.exporting_clip) == Some(clip_id)
    }

    /// Whether any export runs.
    pub fn is_busy(&self) -> bool {
        self.exporting.load(Ordering::SeqCst)
    }

    /// Stops the export with `ticket`: at once if it runs (its temporary file is removed and
    /// it returns the cancelled error), or as soon as it starts if it has not yet. A cancel
    /// for any other ticket never touches the running export. Once finishing has begun to
    /// change the library (see `export::finish`) a cancel is too late and does nothing.
    pub fn cancel_export(&self, ticket: u64) {
        let mut asked = lock(&self.asked);
        *asked = Some(ticket);
        if *lock(&self.running) == Some(ticket) {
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
        let p = ExportProgress { clip_id: 4, fraction: 0.5, eta_s: None, normalising: true };
        assert_eq!(
            serde_json::to_value(&p).unwrap(),
            serde_json::json!({ "clipId": 4, "fraction": 0.5, "etaS": null, "normalising": true })
        );
    }

    #[test]
    fn a_folder_move_and_a_second_export_have_their_own_markers() {
        assert!(BUSY_MESSAGE.starts_with("[export-busy] "));
        assert!(MOVE_RUNNING_MESSAGE.starts_with("[export-folder-moving] "), "{MOVE_RUNNING_MESSAGE}");
    }

    #[test]
    fn a_second_export_is_refused_while_one_runs() {
        let dir = tempfile::tempdir().unwrap();
        let editor = Editor::new(dir.path());
        let _running = editor.exporting.swap(true, Ordering::SeqCst);
        let clip = clip_stub();
        let err = editor
            .export(
                1,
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
            1,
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
    fn the_draft_goes_when_the_edit_was_saved_even_as_a_new_clip() {
        let dir = tempfile::tempdir().unwrap();
        let editor = Editor::new(dir.path());
        let p = project(vec![seg(0.0, 1.0, 1.0)]);
        let kept = || {
            AppError::Io(std::io::Error::other(format!(
                "{} [clip 9] The original clip could not be moved to the Recycle Bin.",
                export::KEPT_AS_NEW_PREFIX
            )))
        };
        for (result, gone) in [
            (Ok(clip_stub()), true),
            (Err(kept()), true),
            (Err(AppError::Io(std::io::Error::other("disk full"))), false),
        ] {
            editor.save_draft(&p).unwrap();
            let ok = result.is_ok();
            assert_eq!(editor.finished(7, result).is_ok(), ok);
            assert_eq!(editor.drafts.load(7).is_none(), gone);
        }
    }

    #[test]
    fn the_clip_being_exported_is_known_until_the_export_ends() {
        let dir = tempfile::tempdir().unwrap();
        let editor = Editor::new(dir.path());
        assert!(!editor.is_exporting(7) && !editor.is_busy());
        let seen = std::cell::Cell::new(false);
        let _ = editor.export(
            1,
            &dir.path().join("no-ffmpeg.exe"),
            &clip_stub(),
            &project(vec![seg(0.0, 1.0, 1.0)]),
            cpu(),
            &|_| {},
            |_| unreachable!(),
        );
        // The probe failed at once; afterwards nothing is being exported.
        seen.set(editor.is_exporting(7));
        assert!(!seen.get() && !editor.is_busy());
        let guard = Exporting(&editor);
        editor.exporting.store(true, Ordering::SeqCst);
        *lock(&editor.exporting_clip) = Some(7);
        assert!(editor.is_exporting(7) && !editor.is_exporting(8) && editor.is_busy());
        drop(guard);
        assert!(!editor.is_exporting(7) && !editor.is_busy());
    }

    #[test]
    fn cancel_does_nothing_when_no_export_runs() {
        let dir = tempfile::tempdir().unwrap();
        let editor = Editor::new(dir.path());
        editor.cancel_export(1);
        assert!(!editor.cancel_requested());
    }

    #[test]
    fn a_cancel_before_the_start_stops_that_export_from_the_outset() {
        let dir = tempfile::tempdir().unwrap();
        let editor = Editor::new(dir.path());
        editor.cancel_export(5);
        let running = editor.begin(5, 7).unwrap();
        assert!(editor.cancel_requested());
        drop(running);
        // ...and the export returns cancelled without rendering (no ffmpeg is even probed:
        // without the early stop this would be the probe's error).
        let p = project(vec![seg(0.0, 1.0, 1.0)]);
        editor.save_draft(&p).unwrap();
        let err = editor
            .export(5, &dir.path().join("no-ffmpeg.exe"), &clip_stub(), &p, cpu(), &|_| {}, |_| unreachable!())
            .unwrap_err();
        assert_eq!(err.message(), export::CANCELLED_MESSAGE);
        assert!(!editor.is_busy());
        assert_eq!(editor.drafts.load(7), Some(p), "the draft stays");
    }

    #[test]
    fn a_cancel_during_the_export_raises_the_flag_for_that_export_only() {
        let dir = tempfile::tempdir().unwrap();
        let editor = Editor::new(dir.path());
        let running = editor.begin(8, 7).unwrap();
        assert!(!editor.cancel_requested());
        editor.cancel_export(8);
        assert!(editor.cancel_requested());
        drop(running);
    }

    #[test]
    fn a_cancel_for_an_old_ticket_never_touches_a_later_export() {
        let dir = tempfile::tempdir().unwrap();
        let editor = Editor::new(dir.path());
        // Export 1 was cancelled and ended.
        let first = editor.begin(1, 7).unwrap();
        editor.cancel_export(1);
        drop(first);
        // Export 2 runs: the cancel asked for 1 does not carry over, and a late repeat of it
        // (a stale cancel arriving now) does nothing.
        let second = editor.begin(2, 7).unwrap();
        assert!(!editor.cancel_requested());
        editor.cancel_export(1);
        assert!(!editor.cancel_requested());
        // Its own cancel still works.
        editor.cancel_export(2);
        assert!(editor.cancel_requested());
        drop(second);
        // A cancel for an export that never starts is harmless to the next one.
        editor.cancel_export(3);
        let fourth = editor.begin(4, 7).unwrap();
        assert!(!editor.cancel_requested());
        drop(fourth);
    }

    #[test]
    fn a_cancel_racing_the_start_of_another_export_never_lands_on_it() {
        // Cancels for ticket 1 while exports 2.. start and end on another thread: none of
        // them is ever cancelled.
        let dir = tempfile::tempdir().unwrap();
        let editor = Editor::new(dir.path());
        let done = AtomicBool::new(false);
        std::thread::scope(|s| {
            s.spawn(|| {
                while !done.load(Ordering::SeqCst) {
                    editor.cancel_export(1);
                }
            });
            for ticket in 2..2000 {
                let running = editor.begin(ticket, 7).unwrap();
                assert!(!editor.cancel_requested(), "export {ticket} was cancelled");
                drop(running);
            }
            done.store(true, Ordering::SeqCst);
        });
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
            origin: None,
            loudness: None,
            favourite: false,
        }
    }
}
