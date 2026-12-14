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
pub(crate) struct FfmpegMedia<'a> {
    pub(crate) ffmpeg: &'a Path,
    pub(crate) thumbs_dir: &'a Path,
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
pub fn start(app: &AppHandle, folder: &Path, expect_list: bool) -> Result<ImportSummary> {
    let job = app.try_state::<ImportJob>().ok_or_else(|| AppError::Io(std::io::Error::other("the app is still starting")))?;
    if job.running.swap(true, Ordering::SeqCst) {
        return Err(AppError::InvalidInput("[import-busy] An import is already running.".into()));
    }
    let _running = Running(&job);
    job.cancel.store(false, Ordering::SeqCst);
    let state = app::state(app)?;
    // Set `running` first, then look at `moving`; a move sets `moving`, then looks at
    // `running` (`app::move_clips_dir`): one of the two always sees the other.
    if state.is_moving() {
        return Err(AppError::InvalidInput(
            "[import-busy] The clips folder is being moved; import when that has finished.".into(),
        ));
    }
    // A rescan holds the library gate briefly.
    wait_for_gate(state.library_gate())?;
    let clips_dir = clips_dir(app)?;
    let lease = ffmpeg::acquire(app)?;
    let found = look(folder)?;
    if expect_list && !found.index_found {
        // The preview read Medal's list; without it now, titles and dates would silently be
        // lost (Medal may be saving the list this moment).
        return Err(AppError::InvalidInput(
            "[import-list] Medal's clip list could not be read just now (Medal may be saving it). Try again in a moment.".into(),
        ));
    }
    applog::info(&format!(
        "Medal import: {} clip file(s) found ({} edits), list {}, {} only in Medal's cloud",
        found.candidates.len(),
        found.candidates.iter().filter(|c| c.edit).count(),
        if found.index_found { "read" } else { "not read" },
        found.cloud_only
    ));

    let installed = watcher::installed_games(&state.settings().manual_games);
    let cancelled = || job.cancel.load(Ordering::SeqCst);
    let clock = games::RealClock;
    let store = std::cell::RefCell::new(games::StoreSearch::new(&games::http_get, &clock, &cancelled));
    let mut search = |name: &str| store.borrow_mut().app_id(name);
    let cache = state.paths.theme_cache_dir.clone();
    let fetch_theme = crate::engine::fetch_theme_blocking(cache);
    let fetch_artwork = |game: &crate::types::Game| {
        // Without a Steam app id the theme pipeline searches the store by name: paced like
        // the import's own searches.
        if !game.id.starts_with("steam:") {
            store.borrow_mut().pace();
        }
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
    // `run` catches a failure inside one clip's import; this catches anything else, and puts
    // the thread (a reused worker) back to normal priority either way.
    let summary = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| super::run(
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
    )))
    .unwrap_or_else(|_| {
        set_background(false);
        Err(AppError::Io(std::io::Error::other(
            "[import-internal] The import stopped because of an error inside Overworld (see the log). Clips imported so far are in the library; run the import again for the rest.",
        )))
    });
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library::Library;
    use crate::medal_import::fixture::{FakeMedal, ListedClip};
    use crate::medal_import::{ImportPreview, UNREADABLE_REASON};
    use std::process::Command;

    /// A 3 s Medal-like clip (one AAC track) with the bundled FFmpeg's `encoder`; false when
    /// that encoder does not work on this PC.
    fn make(out: &Path, encoder: &str) -> bool {
        Command::new(crate::editor::samples::ffmpeg())
            .args(["-hide_banner", "-v", "error", "-y", "-f", "lavfi", "-i", "testsrc2=s=640x360:r=30:d=3"])
            .args(["-f", "lavfi", "-i", "sine=f=440:d=3", "-pix_fmt", "yuv420p", "-c:v", encoder, "-c:a", "aac", "-shortest"])
            .arg(out)
            .stderr(std::process::Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
    }

    /// The app's probe and thumbnail through real FFmpeg: H.264 and HEVC clips go in with
    /// their length and a thumbnail; a file with only sound and one that is not a video are
    /// skipped as unreadable, and nothing of them is left.
    #[test]
    #[ignore = "runs the bundled FFmpeg"]
    fn real_ffmpeg_imports_h264_and_hevc_and_skips_what_is_not_a_video() {
        let medal = FakeMedal::new();
        medal.add_game("cat-1", "Ember Run", None);
        let h264 = medal.add_clip(ListedClip::local("Ember Run", "MedalTVEmberRun20261201120000000.mp4"));
        let hevc = medal.add_clip(ListedClip::local("Ember Run", "MedalTVEmberRun20261201130000000.mp4"));
        let sound = medal.add_clip(ListedClip::local("Ember Run", "MedalTVEmberRun20261201140000000.mp4"));
        medal.add_clip(ListedClip { bytes: vec![7u8; 4096], ..ListedClip::local("Ember Run", "MedalTVEmberRun20261201150000000.mp4") });
        medal.write_index();
        assert!(make(&medal.clip_path(&h264), "libopenh264"));
        // HEVC needs a working encoder: the software one in the bundled build crashes on
        // some CPUs, so a hardware one is tried too. Without any, a second H.264 clip.
        let hevc_made = ["hevc_nvenc", "hevc_amf", "hevc_qsv", "hevc_mf"].iter().any(|e| make(&medal.clip_path(&hevc), e));
        if !hevc_made {
            eprintln!("no HEVC encoder works here; the second clip is H.264");
            assert!(make(&medal.clip_path(&hevc), "libopenh264"));
        }
        let status = Command::new(crate::editor::samples::ffmpeg())
            .args(["-hide_banner", "-v", "error", "-y", "-f", "lavfi", "-i", "sine=f=440:d=3", "-c:a", "aac", "-f", "mp4"])
            .arg(medal.clip_path(&sound))
            .status()
            .unwrap();
        assert!(status.success());
        // The list's sizes were for the placeholder bytes: list them again.
        medal.write_index();

        let dest = tempfile::tempdir().unwrap();
        let clips_dir = dest.path().join("Clips");
        let thumbs = dest.path().join("thumbs");
        std::fs::create_dir_all(&clips_dir).unwrap();
        let library = Library::open_in_memory().unwrap();
        let found = discover::discover(medal.folder(), Some(medal.appdata()), Duration::ZERO).unwrap();
        let ffmpeg = crate::editor::samples::ffmpeg();
        let media = FfmpegMedia { ffmpeg: &ffmpeg, thumbs_dir: &thumbs };
        let free = |_: &Path| Some(1u64 << 40);
        let env = Environment { library: &library, clips_dir: &clips_dir, free_space: &free, now: now() + 3600 };
        let p: ImportPreview = super::super::preview(&found, &env).unwrap();
        assert_eq!(p.new_clips, 4);
        let gate = std::sync::Mutex::new(());
        let summary = super::super::run(
            &found,
            &env,
            Run {
                media: &media,
                installed: &[],
                search: &mut |_| None,
                fetch_artwork: &|_| {},
                cancelled: &|| false,
                progress: &mut |_| {},
                library_gate: &gate,
                recording: &|| false,
                background: &set_background,
                changed: &|| {},
            },
        )
        .unwrap();
        assert_eq!(summary.imported, 2, "{summary:?}");
        assert_eq!(summary.skipped.len(), 2, "{summary:?}");
        assert!(summary.skipped.iter().all(|i| i.reason == UNREADABLE_REASON));
        for clip in library.list_clips().unwrap() {
            assert!((2900..=3200).contains(&clip.duration_ms), "{}", clip.duration_ms);
            let thumb = clip.thumbnail_path.expect("thumbnail");
            assert!(std::fs::metadata(thumb).unwrap().len() > 0);
        }
        let mut left: Vec<_> = std::fs::read_dir(clips_dir.join("Ember Run")).unwrap().flatten().map(|e| e.file_name()).collect();
        left.sort();
        assert_eq!(left.len(), 2, "{left:?}");
    }
}
