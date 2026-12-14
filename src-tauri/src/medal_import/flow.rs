//! The Medal import in the running app: finding Medal's folder, the preview, the import on a
//! blocking thread with progress events, cancel, and the gates it shares with clips-folder
//! moves, rescans and the update install.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use tauri::{AppHandle, Emitter, Manager};

use super::{discover, games, Environment, Media, Run};
use crate::app;
use crate::applog;
use crate::detect::watcher;
use crate::error::{AppError, Result};
use crate::ffmpeg;
use crate::recorder;
use crate::types::{events, ImportPreview, ImportProgress, ImportSummary, RecorderStatus};

/// Debug builds only: a folder used instead of the user's roaming app-data folder when
/// looking for Medal's settings and lists, so a development run never reads a real install.
#[cfg(debug_assertions)]
pub const APPDATA_OVERRIDE_ENV: &str = "OVERWORLD_MEDAL_APPDATA";

/// How long to wait before reading Medal's clip list again when it could not be parsed.
const INDEX_RETRY: Duration = Duration::from_secs(1);
/// Least time between two progress events.
const PROGRESS_EVERY: Duration = Duration::from_millis(200);
/// Least time between two `library-changed` events during an import.
const CHANGED_EVERY: Duration = Duration::from_secs(1);

/// The import that runs (at most one); managed by the app.
#[derive(Default)]
pub struct ImportJob {
    running: AtomicBool,
    cancel: AtomicBool,
}

impl ImportJob {
    pub fn running(&self) -> bool {
        self.running.load(Ordering::SeqCst)
    }
}

/// Clears the running mark when the import ends however it ends.
struct Running<'a>(&'a ImportJob);

impl Drop for Running<'_> {
    fn drop(&mut self) {
        self.0.running.store(false, Ordering::SeqCst);
    }
}

/// Whether an import is running (for the update install, FFmpeg switches and folder moves).
pub fn busy(app: &AppHandle) -> bool {
    app.try_state::<ImportJob>().is_some_and(|j| j.running())
}

/// The roaming app-data folder Medal's `Medal\store` lives in.
fn appdata() -> Option<PathBuf> {
    #[cfg(debug_assertions)]
    if let Some(dir) = std::env::var_os(APPDATA_OVERRIDE_ENV).filter(|v| !v.is_empty()) {
        return Some(PathBuf::from(dir));
    }
    std::env::var_os("APPDATA").filter(|v| !v.is_empty()).map(PathBuf::from)
}

/// Medal's clips folder from its settings, if Medal is installed and the folder exists.
pub fn detect() -> Option<PathBuf> {
    discover::detect_folder(&appdata()?)
}

fn clips_dir(app: &AppHandle) -> Result<PathBuf> {
    let state = app::state(app)?;
    let settings = state.settings();
    settings.clips_dir.ok_or_else(|| AppError::InvalidInput("Choose a clips folder first.".into()))
}

fn look(folder: &Path) -> Result<discover::Discovery> {
    discover::discover(folder, appdata().as_deref(), INDEX_RETRY)
}

fn now() -> i64 {
    chrono::Utc::now().timestamp()
}

/// What an import of `folder` would do.
pub fn preview(app: &AppHandle, folder: &Path) -> Result<ImportPreview> {
    let clips_dir = clips_dir(app)?;
    let found = look(folder)?;
    let state = app::state(app)?;
    let free = |dir: &Path| ffmpeg::store::free_space(dir);
    super::preview(&found, &Environment { library: &state.library, clips_dir: &clips_dir, free_space: &free, now: now() })
}

/// FFmpeg in the app: the rescan's probe (a duration and a video stream) and the saver's
/// thumbnail.
struct FfmpegMedia<'a> {
    ffmpeg: &'a Path,
    thumbs_dir: &'a Path,
}

impl Media for FfmpegMedia<'_> {
    fn probe(&self, file: &Path) -> Option<i64> {
        let args = recorder::command::probe_titles_args(file);
        let out = recorder::child::run(self.ffmpeg, &args, None, Duration::from_secs(30)).ok()?;
        let has_video = out.stderr.lines().any(|l| l.trim_start().starts_with("Stream #") && l.contains("Video:"));
        let duration = app::parse_duration_ms(&out.stderr).filter(|d| *d > 0)?;
        has_video.then_some(duration)
    }

    fn thumbnail(&self, clip: &Path, duration_ms: i64) -> Option<PathBuf> {
        recorder::save::thumbnail(self.ffmpeg, clip, self.thumbs_dir, duration_ms)
    }
}

/// Turns Windows' background mode (low I/O and CPU priority) on or off for this thread.
fn set_background(on: bool) {
    use windows::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_MODE_BACKGROUND_BEGIN, THREAD_MODE_BACKGROUND_END};
    let mode = if on { THREAD_MODE_BACKGROUND_BEGIN } else { THREAD_MODE_BACKGROUND_END };
    // SAFETY: the pseudo-handle of the calling thread is always valid.
    if let Err(e) = unsafe { SetThreadPriority(GetCurrentThread(), mode) } {
        applog::warn(&format!("cannot change the import's priority: {e}"));
    }
}

/// Imports `folder`'s new clips. Refused while another import or a clips-folder move runs,
/// and while FFmpeg is missing (it checks every clip before it goes in). Progress goes out as
/// `medal-import-progress`; the library changes as `library-changed`.
pub fn start(app: &AppHandle, folder: &Path) -> Result<ImportSummary> {
    let job = app.try_state::<ImportJob>().ok_or_else(|| AppError::Io(std::io::Error::other("the app is still starting")))?;
    if job.running.swap(true, Ordering::SeqCst) {
        return Err(AppError::InvalidInput("[import-busy] An import is already running.".into()));
    }
    let _running = Running(&job);
    job.cancel.store(false, Ordering::SeqCst);
    let state = app::state(app)?;
    // A clips-folder move holds the library gate throughout, a rescan briefly.
    wait_for_gate(state.library_gate())?;
    let clips_dir = clips_dir(app)?;
    let lease = ffmpeg::acquire(app)?;
    let found = look(folder)?;
    applog::info(&format!(
        "Medal import: {} clip file(s) found, list {}, {} only in Medal's cloud",
        found.candidates.len(),
        if found.index_found { "read" } else { "not read" },
        found.cloud_only
    ));

    let installed = watcher::installed_games(&state.settings().manual_games);
    let cancelled = || job.cancel.load(Ordering::SeqCst);
    let clock = games::RealClock;
    let mut store = games::StoreSearch::new(&games::http_get, &clock, &cancelled);
    let mut search = |name: &str| store.app_id(name);
    let cache = state.paths.theme_cache_dir.clone();
    let fetch_theme = crate::engine::fetch_theme_blocking(cache);
    let fetch_artwork = |game: &crate::types::Game| {
        let _ = fetch_theme(game);
    };
    let mut last_progress: Option<Instant> = None;
    let mut progress = |p: &ImportProgress| {
        let finished = p.done == p.total && p.bytes_done == p.bytes_total;
        if finished || last_progress.is_none_or(|t| t.elapsed() >= PROGRESS_EVERY) {
            last_progress = Some(Instant::now());
            let _ = app.emit_to("main", events::MEDAL_IMPORT_PROGRESS, p.clone());
        }
    };
    let recording = || matches!(state.engine.status(), RecorderStatus::Buffering { .. } | RecorderStatus::Paused { .. });
    let last_changed = std::cell::Cell::new(None::<Instant>);
    let changed = || {
        if last_changed.get().is_none_or(|t| t.elapsed() >= CHANGED_EVERY) {
            last_changed.set(Some(Instant::now()));
            let _ = app.emit(events::LIBRARY_CHANGED, ());
        }
    };
    let free = |dir: &Path| ffmpeg::store::free_space(dir);
    let media = FfmpegMedia { ffmpeg: &lease.path, thumbs_dir: &state.paths.thumbs_dir };
    let summary = super::run(
        &found,
        &Environment { library: &state.library, clips_dir: &clips_dir, free_space: &free, now: now() },
        Run {
            media: &media,
            installed: &installed,
            search: &mut search,
            fetch_artwork: &fetch_artwork,
            cancelled: &cancelled,
            progress: &mut progress,
            library_gate: state.library_gate(),
            recording: &recording,
            background: &set_background,
            changed: &changed,
        },
    );
    let _ = app.emit(events::LIBRARY_CHANGED, ());
    match &summary {
        Ok(s) => applog::info(&format!(
            "Medal import ended: {} of {} imported, {} already, {} skipped, {} failed, {} cloud-only{}",
            s.imported,
            s.total,
            s.already_imported,
            s.skipped.len(),
            s.failed.len(),
            s.cloud_only,
            if s.cancelled { ", cancelled" } else { "" }
        )),
        Err(e) => applog::warn(&format!("Medal import refused: {e}")),
    }
    summary
}

/// How long a new import waits for a rescan to end before it is refused as busy.
const GATE_WAIT: Duration = Duration::from_secs(5);

/// Waits up to [`GATE_WAIT`] until no rescan or clips-folder move holds the library gate.
fn wait_for_gate(gate: &std::sync::Mutex<()>) -> Result<()> {
    let started = Instant::now();
    loop {
        match gate.try_lock() {
            Ok(_) | Err(std::sync::TryLockError::Poisoned(_)) => return Ok(()),
            Err(std::sync::TryLockError::WouldBlock) if started.elapsed() >= GATE_WAIT => {
                return Err(AppError::InvalidInput(
                    "[import-busy] The library is busy (a rescan or a clips-folder move is running). Try again when it has finished.".into(),
                ))
            }
            Err(std::sync::TryLockError::WouldBlock) => std::thread::sleep(Duration::from_millis(50)),
        }
    }
}

/// Asks a running import to stop (the clip being copied is thrown away).
pub fn cancel(app: &AppHandle) {
    if let Some(job) = app.try_state::<ImportJob>() {
        job.cancel.store(true, Ordering::SeqCst);
    }
}
