//! FFmpeg: a separate open-source program (LGPL), not part of Overworld and not in its
//! installer. Overworld downloads the publisher's build into its own data folder on first
//! start (see `source.rs` for where from and how it is checked), or uses an `ffmpeg.exe` the
//! user picks. Until one is there, recording, thumbnails and the editor are off and say so.
//!
//! - `source.rs`: the pinned build, the fallback, the allowed hosts.
//! - `fetch.rs`: the HTTP download. `archive.rs`: taking `ffmpeg.exe` out of the zip.
//! - `capability.rs`: whether an `ffmpeg.exe` has everything the app uses.
//! - `store.rs`: the folder, the sidecar, temporary files. `machine.rs`: what the UI sees.
//! - `manager.rs`: the flow. This file: the Tauri side (state, events, commands' bodies).
//!
//! Debug builds only: [`DEV_ENV`] uses the developer copy fetched by
//! `scripts/fetch-ffmpeg.ps1`, [`PICK_ENV`] answers the file dialog, and the `OVERWORLD_FFMPEG_*`
//! switches of `source.rs` replace the download addresses. None exists in a release build.

pub mod archive;
pub mod capability;
pub mod fetch;
pub mod machine;
pub mod manager;
pub mod source;
pub mod store;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use tauri::{AppHandle, Emitter, Manager as _};

use crate::app;
use crate::applog;
use crate::error::{AppError, Result};
pub use machine::{FfmpegInfo, FfmpegStatus};
pub use manager::{Lease, Manager, MISSING_MESSAGE};

/// Event with the [`FfmpegStatus`].
pub const STATE_EVENT: &str = "ffmpeg-state";

/// Debug builds only: set (not `0`) to use `src-tauri/binaries/ffmpeg-x86_64-pc-windows-msvc.exe`
/// (fetched by `scripts/fetch-ffmpeg.ps1`) when no own file is set, instead of the download.
pub const DEV_ENV: &str = "OVERWORLD_FFMPEG_DEV";

/// The developer copy, in debug builds with [`DEV_ENV`] set; never in a release build.
#[cfg(debug_assertions)]
fn dev_copy() -> Option<PathBuf> {
    app::detection_disabled(std::env::var_os(DEV_ENV)).then(dev_path)
}
#[cfg(not(debug_assertions))]
fn dev_copy() -> Option<PathBuf> {
    None
}

/// Where `scripts/fetch-ffmpeg.ps1` puts FFmpeg for development and tests.
#[cfg(any(test, debug_assertions))]
pub fn dev_path() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("binaries/ffmpeg-x86_64-pc-windows-msvc.exe")
}

/// The app's side of the manager.
pub struct TauriHost {
    app: AppHandle,
}

impl manager::Host for TauriHost {
    fn publish(&self, status: &FfmpegStatus) {
        let _ = self.app.emit(STATE_EVENT, status);
    }
    fn busy(&self) -> Option<machine::Busy> {
        app::ffmpeg_busy(&self.app)
    }
    fn check(&self, exe: &Path) -> std::result::Result<capability::Capabilities, capability::CapabilityError> {
        capability::check(exe)
    }
    fn save_custom_path(&self, path: Option<&Path>) -> Result<()> {
        app::set_ffmpeg_custom_path(&self.app, path)
    }
    fn available(&self, info: &FfmpegInfo, fresh: bool) {
        app::ffmpeg_available(&self.app, info, fresh);
    }
    fn release_for_replace(&self) {
        if let Ok(state) = app::state(&self.app) {
            state.engine.hold_desktop();
        }
    }
    fn replace_abandoned(&self) {
        if let Ok(state) = app::state(&self.app) {
            state.engine.release_desktop();
        }
    }
}

/// The managed state.
pub struct Ffmpeg(pub Arc<Manager<TauriHost>>);

/// Sets up the manager (state "checking" until [`resolve_at_startup`] runs).
pub fn init(app: &AppHandle, data_dir: &Path) {
    let sources = source::Sources::from_env();
    if sources.overridden() {
        applog::info("FFmpeg download addresses are overridden by developer switches (debug build)");
    }
    let manager = Manager::new(store::Store::under(data_dir), sources, fetch::LIMITS, TauriHost { app: app.clone() });
    app.manage(Ffmpeg(Arc::new(manager)));
}

fn managed(app: &AppHandle) -> Result<Arc<Manager<TauriHost>>> {
    app.try_state::<Ffmpeg>()
        .map(|f| f.0.clone())
        .ok_or_else(|| AppError::Io(std::io::Error::other("the app is still starting")))
}

/// Finds FFmpeg at start-up (blocking; call on the start-up thread). True if one is there.
pub fn resolve_at_startup(app: &AppHandle, custom: Option<&Path>) -> bool {
    let Ok(m) = managed(app) else { return false };
    m.resolve(custom, dev_copy().as_deref());
    m.current_path().is_some()
}

/// The FFmpeg to run, held in use while the lease lives; [`AppError::FfmpegMissing`] while
/// there is none.
pub fn acquire(app: &AppHandle) -> Result<Lease> {
    managed(app)?.acquire()
}

/// Whether FFmpeg is there now.
pub fn available(app: &AppHandle) -> bool {
    managed(app).is_ok_and(|m| m.current_path().is_some())
}

pub fn status(app: &AppHandle) -> Result<FfmpegStatus> {
    Ok(managed(app)?.status())
}

/// Starts the download (also Retry) in the background; progress arrives as [`STATE_EVENT`].
pub fn download(app: &AppHandle) -> Result<FfmpegStatus> {
    let m = managed(app)?;
    let cancel = m.begin_download()?;
    spawn_run(m.clone(), cancel);
    Ok(m.status())
}

fn spawn_run(m: Arc<Manager<TauriHost>>, cancel: fetch::Cancel) {
    tauri::async_runtime::spawn(async move { m.run_download(cancel).await });
}

pub fn cancel(app: &AppHandle) -> Result<()> {
    managed(app)?.cancel();
    Ok(())
}

/// The existing-install dialog: true once when FFmpeg is missing after setup; the download
/// then starts.
pub fn take_offer(app: &AppHandle) -> Result<bool> {
    let m = managed(app)?;
    let setup_complete = app::state(app)?.settings().setup_complete;
    if !m.take_offer(setup_complete) {
        return Ok(false);
    }
    applog::info("FFmpeg is missing: offering the download once");
    if let Ok(cancel) = m.begin_download() {
        spawn_run(m.clone(), cancel);
    }
    Ok(true)
}

/// Debug builds only: the file "Use my own ffmpeg.exe" picks, without showing the dialog
/// (so an automated test can drive it).
pub const PICK_ENV: &str = "OVERWORLD_FFMPEG_PICK";

#[cfg(debug_assertions)]
fn scripted_pick() -> Option<PathBuf> {
    std::env::var_os(PICK_ENV).filter(|v| !v.is_empty()).map(PathBuf::from)
}
#[cfg(not(debug_assertions))]
fn scripted_pick() -> Option<PathBuf> {
    None
}

/// "Use my own ffmpeg.exe": a file dialog, then the check. `None` if the dialog was closed.
pub async fn pick_custom(app: &AppHandle) -> Result<Option<FfmpegStatus>> {
    let picked = match scripted_pick() {
        Some(path) => Some(path),
        None => app::pick_exe(app, "ffmpeg.exe").await?,
    };
    let Some(path) = picked else { return Ok(None) };
    let m = managed(app)?;
    app::blocking(move || m.use_custom(&path)).await.map(Some)
}

/// "Download the standard build": the downloaded one if present, else a download.
pub async fn use_managed(app: &AppHandle) -> Result<FfmpegStatus> {
    let m = managed(app)?;
    let worker = m.clone();
    if let Some(cancel) = app::blocking(move || worker.use_managed()).await? {
        spawn_run(m.clone(), cancel);
    }
    Ok(m.status())
}
