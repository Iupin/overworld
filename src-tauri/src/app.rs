//! The app shell: shared state and paths, tray, single instance, autostart, window
//! behaviour, and the flows behind the commands (`commands.rs` only calls into here).
//!
//! Threading: everything that can block (disk, ffmpeg, WASAPI, the library, hotkey
//! registration, which waits for the main thread) runs on a blocking thread via
//! [`blocking`] or a thread of its own, never on the main thread. The main thread never
//! waits for those threads, so their waits on it cannot deadlock.

use std::ffi::OsString;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use tauri::menu::{Menu, MenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Emitter, Manager, RunEvent, State, Window, WindowEvent};
use tauri_plugin_autostart::ManagerExt as _;
use tauri_plugin_dialog::DialogExt;
use tauri_plugin_notification::NotificationExt;

use crate::applog;
use crate::audio;
use crate::chime;
use crate::clips_move::{self, same_path, LibraryMoves, MoveJournal, PendingRepoints, SwitchDeps};
use crate::detect::watcher;
use crate::editor::{self, export::FinishContext, graph::EncoderChoice, media::EditorMedia, model::EditProject, Editor};
use crate::encoder::RateControl;
use crate::engine::{self, Engine, RecorderInit, Shell};
use crate::error::{AppError, Result};
use crate::hotkey;
use crate::library::names::remove_stale_recorder_temps;
use crate::library::{Library, NewClip};
use crate::mic_session::MicSession;
use crate::notice::{self, LiveTheme, Route};
use crate::platform;
use crate::library::FileProbe;
use crate::recorder::command::{clip_track_titles, probe_titles_args};
use crate::recorder::{self, Recorder, SavedClip};
use crate::settings;
use crate::theme;
use crate::types::{
    events, About, CaptureMode, Clip, ClipSaveFailed, Game, InGameNotice, NoticeKind, RecorderStatus,
    Settings, Theme, VideoEncoder,
};
use crate::updater;

/// Command-line argument the autostart entry passes: start in the tray.
pub const MINIMIZED_ARG: &str = "--minimized";
const MAIN_WINDOW: &str = "main";
const TRAY_ID: &str = "main";
const APP_NAME: &str = "Overworld";
/// File name of the bundled ffmpeg sidecar next to the installed executable.
const FFMPEG_SIDECAR: &str = "ffmpeg.exe";
/// Where `scripts/fetch-ffmpeg.ps1` puts ffmpeg for development builds.
const FFMPEG_DEV: &str = "binaries/ffmpeg-x86_64-pc-windows-msvc.exe";
/// Source of the pinned ffmpeg build (scripts/fetch-ffmpeg.ps1).
pub const FFMPEG_SOURCE_URL: &str =
    "https://github.com/FFmpeg/FFmpeg/tree/b19b76de5528db185d0887a931957afbb16d3194";
/// Version of the pinned ffmpeg build (scripts/fetch-ffmpeg.ps1), as `ffmpeg -version`
/// reports it.
pub const FFMPEG_PINNED_VERSION: &str = "n9.1-7-gb19b76de55-20261130";
/// The pinned build's licence text, relative to the resource folder (the install folder,
/// or target\<profile> in development). Bundled through `bundle.resources` in
/// tauri.conf.json; written by scripts/fetch-ffmpeg.ps1 from the verified archive.
pub const FFMPEG_LICENSE_RESOURCE: &str = "resources/FFMPEG-LICENSE.txt";
/// Notices of the third-party code compiled into the app (noise suppression), installed
/// beside the ffmpeg licence.
pub const THIRD_PARTY_NOTICES_RESOURCE: &str = "resources/THIRD-PARTY-NOTICES.txt";
/// Overworld's own licence (the repository's LICENSE, MIT), installed beside the notices.
pub const APP_LICENSE_RESOURCE: &str = "resources/LICENSE.txt";
/// The same licence, compiled in for the About view.
pub const APP_LICENSE: &str = include_str!("../../LICENSE");
const NO_GAME_MESSAGE: &str = "No game is being recorded";
/// Title of the notification shown when the recorder fails.
const RECORDING_STOPPED_TITLE: &str = "Recording stopped";
/// Developer and testing switch, not a user setting: an environment variable that moves
/// the app's data folder (settings, library, caches, log, the recording buffer and the
/// WebView2 profile) elsewhere, so a development or test run shares nothing with the
/// installed app's profile. While it is set, autostart is not managed (the installed app's
/// autostart entry is left as it is; see [`apply_autostart`]). Logged at startup when set.
pub const DATA_DIR_ENV: &str = "OVERWORLD_DATA_DIR";

/// Developer and testing switch, not a user setting: while this environment variable is set
/// (to anything but empty or `0`), the app neither chooses an encoder nor starts the game
/// watcher, so no game is detected or recorded in that run. Use it with [`DATA_DIR_ENV`] for
/// any test run on a machine where games may be running. Logged at startup when set.
pub const NO_DETECTION_ENV: &str = "OVERWORLD_NO_DETECTION";

/// Whether [`NO_DETECTION_ENV`] is set to switch detection off.
pub fn detection_disabled(value: Option<OsString>) -> bool {
    value.is_some_and(|v| !v.is_empty() && v != "0")
}

/// The folder named by [`DATA_DIR_ENV`], if set and not empty.
pub fn data_dir_override(value: Option<OsString>) -> Option<PathBuf> {
    value.filter(|v| !v.is_empty()).map(PathBuf::from)
}

/// Where the app keeps its files.
#[derive(Debug, Clone, PartialEq)]
pub struct AppPaths {
    pub settings_file: PathBuf,
    pub db_file: PathBuf,
    pub thumbs_dir: PathBuf,
    pub theme_cache_dir: PathBuf,
    pub buffer_root: PathBuf,
    pub encoder_cache: PathBuf,
    /// Clips whose library entry does not point at them yet (see `clips_move`).
    pub pending_repoints: PathBuf,
    /// Marks a clips-folder move as in progress, for repairs after a crash.
    pub move_marker: PathBuf,
}

impl AppPaths {
    /// Everything under `data_dir` except the recording buffer, which goes under `temp_dir`.
    pub fn under(data_dir: &Path, temp_dir: &Path) -> Self {
        AppPaths {
            settings_file: data_dir.join("settings.json"),
            db_file: data_dir.join("library.db"),
            thumbs_dir: data_dir.join("thumbs"),
            theme_cache_dir: data_dir.join("theme-cache"),
            buffer_root: temp_dir.join("overworld-buffer"),
            encoder_cache: data_dir.join("encoder.json"),
            pending_repoints: data_dir.join("pending-repoints.json"),
            move_marker: data_dir.join("move-in-progress.json"),
        }
    }

    /// The paths for `data_dir`. With an overridden data folder the recording buffer goes
    /// there too, so a development or test run shares nothing with the installed app.
    pub fn for_data_dir(data_dir: &Path, overridden: bool) -> Self {
        if overridden {
            Self::under(data_dir, data_dir)
        } else {
            Self::under(data_dir, &std::env::temp_dir())
        }
    }
}

pub struct AppState {
    /// Read with [`AppState::settings`]. Written only by `commit_settings`, under
    /// `settings_write`. Held only for quick reads and writes. Shared with the engine.
    settings: Arc<Mutex<Settings>>,
    pub library: Library,
    /// Detection, recording and theming (see `engine.rs`). Its recorder is set once the
    /// encoder is known, which can take a while.
    pub engine: Arc<Engine<Recorder>>,
    pub paths: AppPaths,
    /// Serialises read-modify-write-save of the settings (`settings::save` uses a fixed
    /// temporary file name, and a hotkey change must not interleave with another).
    settings_write: Mutex<()>,
    /// A hotkey or tray save is running; further presses are ignored until it ends.
    saving: AtomicBool,
    /// A clips-folder move is running; a second one is refused as busy.
    moving: AtomicBool,
    /// Held by a clips-folder move for its whole length and by each library rescan, so a
    /// rescan never runs while files are moving (it would see a moved file as gone).
    scan_or_move: Mutex<()>,
    /// Where moved clips went, for a save that finishes during a move.
    journal: MoveJournal,
    /// What failed or crashed moves left to repair; repaired at startup and before every
    /// rescan and move.
    pending: PendingRepoints,
    /// Folders added to the webview's asset scope for library clips (lowercased).
    allowed_dirs: Mutex<std::collections::HashSet<String>>,
    /// The microphone test of Settings → Audio.
    pub mic: MicSession,
}

impl AppState {
    pub fn new(
        settings: Arc<Mutex<Settings>>,
        library: Library,
        engine: Arc<Engine<Recorder>>,
        paths: AppPaths,
    ) -> Self {
        AppState {
            settings,
            library,
            engine,
            pending: PendingRepoints::new(
                paths.pending_repoints.clone(),
                paths.move_marker.clone(),
            ),
            paths,
            settings_write: Mutex::new(()),
            saving: AtomicBool::new(false),
            moving: AtomicBool::new(false),
            scan_or_move: Mutex::new(()),
            journal: MoveJournal::default(),
            allowed_dirs: Mutex::new(std::collections::HashSet::new()),
            mic: MicSession::default(),
        }
    }

    /// A copy of the current settings.
    pub fn settings(&self) -> Settings {
        lock(&self.settings).clone()
    }

    pub fn recorder(&self) -> Option<&Recorder> {
        self.engine.recorder()
    }
}

/// Locks a mutex, recovering from poisoning (every value guarded here stays consistent
/// between statements, so a panic elsewhere cannot leave it half-written).
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|p| p.into_inner())
}

/// The managed [`AppState`]; an error only if called before setup managed it.
pub fn state(app: &AppHandle) -> Result<State<'_, AppState>> {
    app.try_state::<AppState>()
        .ok_or_else(|| AppError::Io(io::Error::other("the app is still starting")))
}

/// Runs `f` on a blocking thread and returns its result.
pub async fn blocking<T: Send + 'static>(
    f: impl FnOnce() -> Result<T> + Send + 'static,
) -> Result<T> {
    tauri::async_runtime::spawn_blocking(f)
        .await
        .map_err(|e| AppError::Io(io::Error::other(format!("background task failed: {e}"))))?
}

/// The bundled ffmpeg: beside the executable in an installed build, and the file fetched by
/// `scripts/fetch-ffmpeg.ps1` in a development build. Never one from `PATH`.
pub fn ffmpeg_path() -> PathBuf {
    if cfg!(debug_assertions) {
        return Path::new(env!("CARGO_MANIFEST_DIR")).join(FFMPEG_DEV);
    }
    std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(|dir| dir.join(FFMPEG_SIDECAR)))
        // A relative path with a folder part is never looked up on PATH.
        .unwrap_or_else(|| Path::new(".").join(FFMPEG_SIDECAR))
}

// ---- startup ----

/// The save hotkey to register when the app starts: only once setup is complete (setup
/// registers it itself when it completes).
pub fn startup_hotkey(settings: &Settings) -> Option<&str> {
    settings.setup_complete.then_some(settings.hotkey.as_str())
}

/// The engine's link to the UI: events to the webview and the tray tooltip. Runs on the
/// engine's status thread and the watcher and theme threads, never on the main thread.
/// Setting the tooltip waits for the main thread, which never waits for those threads.
struct TauriShell {
    app: AppHandle,
}

impl Shell for TauriShell {
    fn status_changed(&self, status: &RecorderStatus) {
        let _ = self.app.emit(events::STATUS_CHANGED, status);
        if let Some(tray) = self.app.tray_by_id(TRAY_ID) {
            let _ = tray.set_tooltip(Some(tooltip_for(status)));
        }
    }

    fn theme_changed(&self, theme: &Theme) {
        if let Some(live) = self.app.try_state::<LiveTheme>() {
            *lock(&live.0) = Some(theme.clone());
        }
        let _ = self.app.emit(events::THEME_CHANGED, theme);
    }

    fn recording_stopped(&self, reason: &str) {
        notify_titled(&self.app, RECORDING_STOPPED_TITLE, reason);
    }

    fn recording_restarted(&self) {
        let _ = self.app.emit(events::RECORDING_RESTARTED, ());
    }
}

/// The Tauri `setup` hook. In order: data folder and log, settings, library, engine, tray
/// and window (shown at once), hotkey and autostart (once setup is complete); then on a
/// background thread: repairs left by an earlier move, encoder choice and recorder,
/// library rescan, and the game watcher; and the update check (see `updater.rs`).
pub fn setup(app: &mut tauri::App) -> std::result::Result<(), Box<dyn std::error::Error>> {
    let handle = app.handle().clone();
    let overridden = data_dir_override(std::env::var_os(DATA_DIR_ENV));
    let data_dir = match &overridden {
        Some(dir) => dir.clone(),
        None => handle.path().app_local_data_dir()?,
    };
    let paths = AppPaths::for_data_dir(&data_dir, overridden.is_some());
    for dir in [&data_dir, &paths.thumbs_dir, &paths.theme_cache_dir] {
        // Failures surface later where the folder is needed.
        let _ = fs::create_dir_all(dir);
    }
    applog::init(&data_dir);
    applog::info(&format!(
        "Overworld {} starting (Windows build {}); data folder {}{}",
        handle.package_info().version,
        platform::windows_build(),
        data_dir.display(),
        if overridden.is_some() { format!(" (from {DATA_DIR_ENV})") } else { String::new() }
    ));
    if overridden.is_some() {
        applog::info(&format!(
            "{DATA_DIR_ENV} is set: a developer/testing switch; this run uses its own data \
             folder and does not manage autostart"
        ));
    }
    let no_detection = detection_disabled(std::env::var_os(NO_DETECTION_ENV));
    if no_detection {
        applog::info(&format!(
            "{NO_DETECTION_ENV} is set: a developer/testing switch; this run detects and records \
             no game (no encoder choice, no game watcher)"
        ));
    }
    let settings = match settings::try_load(&paths.settings_file) {
        Ok(settings) => settings,
        Err(e) => {
            // Left untouched on disk: nothing is saved over it unless the user changes a
            // setting in this run.
            applog::error(&format!("settings not loaded; running with defaults: {e}"));
            notify(
                &handle,
                "Overworld could not read its settings file (another program may be using \
                 it). Close that program and restart Overworld.",
            );
            Settings::default()
        }
    };
    let library = match Library::open(&paths.db_file) {
        Ok(library) => {
            applog::info(&format!("library opened: {}", paths.db_file.display()));
            library
        }
        Err(e) => {
            applog::error(&format!(
                "cannot open the clip library {}: {e}",
                paths.db_file.display()
            ));
            notify(
                &handle,
                "The clip library could not be opened; clips will not be remembered.",
            );
            Library::open_in_memory()?
        }
    };

    allow_asset_dir(&handle, &paths.thumbs_dir);
    allow_asset_dir(&handle, &paths.theme_cache_dir);
    // The editor's preview media: cleared at every start (nothing in it is in use yet),
    // readable by the webview. Its drafts folder is not.
    let clip_editor = Editor::new(&data_dir);
    clip_editor.sweep_cache();
    let _ = fs::create_dir_all(clip_editor.cache_root());
    allow_asset_dir(&handle, clip_editor.cache_root());
    app.manage(clip_editor);
    if let Some(dir) = &settings.clips_dir {
        allow_asset_dir(&handle, dir);
    }
    app.manage(hotkey::CurrentHotkey::default());
    app.manage(LiveTheme::default());
    let hotkey_text = startup_hotkey(&settings).map(str::to_string);
    let setup_complete = settings.setup_complete;
    let autostart = settings.autostart;
    let shared = Arc::new(Mutex::new(settings));
    let source = shared.clone();
    let engine = Engine::new(
        Arc::new(TauriShell { app: handle.clone() }),
        Arc::new(move || lock(&source).clone()),
        engine::fetch_theme_blocking(paths.theme_cache_dir.clone()),
    );
    app.manage(AppState::new(shared, library, engine, paths));

    build_tray(&handle)?;
    notice::create(&handle);
    #[cfg(debug_assertions)]
    if no_detection {
        notice::debug_demo(&handle);
    }
    updater::init(&handle, &data_dir);
    // Right after an update the installer restarts the app with the arguments it had (also
    // `--minimized` from autostart): the window opens anyway, to say what is new.
    let just_updated =
        setup_complete && updater::just_updated(&data_dir, &handle.package_info().version.to_string());
    if !std::env::args().any(|a| a == MINIMIZED_ARG) || just_updated {
        show_main_window(&handle);
    }
    if let Some(text) = hotkey_text {
        // On the main thread, registration runs directly.
        match hotkey::register(&handle, &text) {
            Ok(()) => applog::info(&format!("save hotkey registered: {text}")),
            Err(e) => {
                applog::warn(&format!("save hotkey {text} not registered: {e}"));
                notify(&handle, &format!("The save hotkey is not active: {e}"));
            }
        }
    }
    if setup_complete {
        apply_autostart(&handle, autostart);
    }

    std::thread::Builder::new()
        .name("overworld-startup".into())
        .spawn(move || {
            let Ok(state) = state(&handle) else { return };
            {
                // Repairs left by a move that failed or was cut off in an earlier run,
                // before the first rescan.
                let _no_moves = lock(&state.scan_or_move);
                let clips_dir = state.settings().clips_dir;
                if let Err(e) = state
                    .pending
                    .repair(&LibraryMoves(&state.library), clips_dir.as_deref())
                {
                    applog::warn(&format!("library repairs postponed: {e}"));
                }
                // This process has just started, so any recorder temporary file in the
                // clips folder is a leftover of an earlier run (e.g. a crash mid-save).
                // Also in earlier clips folders that still hold clips: an export writes its
                // temporary file beside the clip it edits.
                let clips = state.library.list_clips().unwrap_or_default();
                let mut folders = clip_folder_parents(&clips, Path::is_dir);
                if let Some(dir) = &clips_dir {
                    if !folders.iter().any(|f| same_path(f, dir)) {
                        folders.push(dir.clone());
                    }
                }
                for dir in &folders {
                    let removed = remove_stale_recorder_temps(dir, std::process::id());
                    if removed > 0 {
                        applog::info(&format!(
                            "deleted {removed} leftover temporary clip file(s) in {}",
                            dir.display()
                        ));
                    }
                }
            }
            prune_drafts(&handle, &state);
            // Clips left in an earlier clips folder stay playable.
            allow_library_dirs(&handle, &state);
            if no_detection {
                applog::warn(&format!(
                    "game detection and recording are OFF for this run ({NO_DETECTION_ENV} is set); \
                     unset it to record games"
                ));
                state.engine.set_detection_off();
                if setup_complete {
                    rescan_in_background(&handle);
                }
                return;
            }
            let ffmpeg = ffmpeg_path();
            applog::info(&format!(
                "bundled ffmpeg: {}{}",
                ffmpeg.display(),
                if ffmpeg.is_file() { "" } else { " (missing)" }
            ));
            engine::init_recorder(
                &state.engine,
                RecorderInit {
                    ffmpeg,
                    buffer_root: state.paths.buffer_root.clone(),
                    encoder_cache: state.paths.encoder_cache.clone(),
                    app_version: handle.package_info().version.to_string(),
                },
            );
            if setup_complete {
                rescan_in_background(&handle);
            }
            // After the encoder choice (not required: a game seen earlier is recorded once
            // the recorder is set, see `Engine::set_recorder`).
            state.engine.start_watcher(watcher::installed_games);
            applog::info("game watcher started");
        })?;
    Ok(())
}

/// Allows the webview's asset protocol to read files under `dir` (clips, thumbnails,
/// artwork). Best effort: a failure only means images or videos do not show.
///
/// Scope notes (accepted):
/// - The capability `dialog:allow-open` (capabilities/default.json, for the "Add game" exe
///   picker) lets a file the user picks in that dialog be added to the asset scope by the
///   dialog plugin. That only widens the scope through an explicit choice by the user.
/// - Tauri's scope cannot remove a folder once allowed, so after a clips-folder move the
///   old folder stays readable by the webview until the app restarts.
pub fn allow_asset_dir(app: &AppHandle, dir: &Path) {
    if let Err(e) = app.asset_protocol_scope().allow_directory(dir, true) {
        applog::warn(&format!("cannot allow {} for the webview: {e}", dir.display()));
    }
}

/// The folders that hold the library's clips, for the asset scope: the parent of each
/// clip's game folder (`<clips folder>\<game>\<clip>.mp4` gives `<clips folder>`), once
/// each (compared case-insensitively), in first-seen order, and only those that `exists`.
/// Covers clips left in an earlier clips folder ("Don't move"). A clip with no game folder
/// (directly in a drive root) adds nothing.
pub fn clip_folder_parents(clips: &[Clip], exists: impl Fn(&Path) -> bool) -> Vec<PathBuf> {
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    for clip in clips {
        let Some(parent) = clip.path.parent().and_then(Path::parent) else {
            continue;
        };
        if parent.as_os_str().is_empty() {
            continue;
        }
        let key = parent.to_string_lossy().to_lowercase();
        if seen.insert(key) && exists(parent) {
            out.push(parent.to_path_buf());
        }
    }
    out
}

/// Allows the webview to play every clip in the library ([`clip_folder_parents`]), not only
/// those in the current clips folder. Folders allowed before are not allowed again.
fn allow_library_dirs(app: &AppHandle, state: &AppState) {
    let clips = match state.library.list_clips() {
        Ok(clips) => clips,
        Err(e) => {
            applog::warn(&format!("cannot list clips for the webview's scope: {e}"));
            return;
        }
    };
    for dir in clip_folder_parents(&clips, Path::is_dir) {
        if lock(&state.allowed_dirs).insert(dir.to_string_lossy().to_lowercase()) {
            allow_asset_dir(app, &dir);
        }
    }
}

/// Registers or removes the autostart entry (which starts the app with `--minimized`).
/// Does nothing when [`DATA_DIR_ENV`] is set.
pub fn apply_autostart(app: &AppHandle, enabled: bool) {
    if data_dir_override(std::env::var_os(DATA_DIR_ENV)).is_some() {
        // A development or test run must not change the installed app's autostart entry.
        applog::info(&format!("autostart left unchanged ({DATA_DIR_ENV} is set)"));
        return;
    }
    let autolaunch = app.autolaunch();
    let result = if enabled {
        autolaunch.enable()
    } else {
        autolaunch.disable()
    };
    if let Err(e) = result {
        applog::warn(&format!("cannot change autostart: {e}"));
    }
}

/// The Tauri run-event hook: stops the microphone test, the watcher and the recording when
/// the app exits.
pub fn on_run_event(app: &AppHandle, event: RunEvent) {
    if let RunEvent::Exit = event {
        applog::info("exiting");
        if let Ok(state) = state(app) {
            state.mic.stop();
            state.engine.shutdown();
        }
    }
}

/// Stops the microphone test without waiting: the main window can no longer be seen.
fn stop_mic_test_unseen(window: &Window) {
    if let Ok(state) = state(window.app_handle()) {
        state.mic.stop_detached();
    }
}

/// A page (re)load in the main window: the new page knows of no running microphone test
/// or hotkey recording, so a test left by the previous page is stopped and a save hotkey it
/// suspended is registered again.
pub fn on_page_load(webview: &tauri::Webview, payload: &tauri::webview::PageLoadPayload<'_>) {
    if webview.label() == MAIN_WINDOW && payload.event() == tauri::webview::PageLoadEvent::Started {
        if let Ok(state) = state(webview.app_handle()) {
            state.mic.stop_detached();
        }
        hotkey::resume_detached(webview.app_handle());
    }
}

/// Closing the main window hides it; the app keeps running in the tray. Hiding, minimising
/// and restoring are reported to the interface ([`events::MAIN_WINDOW_SHOWN`]). Hiding and
/// minimising stop the microphone test. Hiding, minimising and losing focus end a hotkey
/// recording the page may have left open: the suspended save hotkey is registered again.
pub fn on_window_event(window: &Window, event: &WindowEvent) {
    if window.label() != MAIN_WINDOW {
        return;
    }
    match event {
        WindowEvent::CloseRequested { api, .. } => {
            api.prevent_close();
            stop_mic_test_unseen(window);
            hotkey::resume_detached(window.app_handle());
            let _ = window.hide();
            let _ = window.emit(events::MAIN_WINDOW_SHOWN, false);
        }
        // Minimising and restoring arrive as resizes.
        WindowEvent::Resized(_) => {
            if let (Ok(visible), Ok(minimized)) = (window.is_visible(), window.is_minimized()) {
                if !visible || minimized {
                    stop_mic_test_unseen(window);
                    hotkey::resume_detached(window.app_handle());
                }
                let _ = window.emit(events::MAIN_WINDOW_SHOWN, visible && !minimized);
                if visible && !minimized {
                    updater::window_shown(window.app_handle());
                }
            }
        }
        WindowEvent::Focused(false) => hotkey::resume_detached(window.app_handle()),
        WindowEvent::Destroyed => {
            stop_mic_test_unseen(window);
            hotkey::resume_detached(window.app_handle());
        }
        _ => {}
    }
}

/// A second launch focuses the running instance's window.
pub fn on_second_instance(app: &AppHandle, _args: Vec<String>, _cwd: String) {
    show_main_window(app);
}

pub fn show_main_window(app: &AppHandle) {
    if let Some(window) = app.get_webview_window(MAIN_WINDOW) {
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
        let _ = window.emit(events::MAIN_WINDOW_SHOWN, true);
    }
    updater::window_shown(app);
}

/// What keeps an update from installing now (the installer closes the app): a game being
/// recorded, a clip being saved, an editor export or a clips-folder move. None while the app
/// is still starting.
pub fn update_busy(app: &AppHandle) -> Option<updater::machine::Busy> {
    let state = state(app).ok()?;
    let recording = matches!(
        state.engine.status(),
        RecorderStatus::Buffering { .. } | RecorderStatus::Paused { .. }
    );
    let exporting = app.try_state::<Editor>().is_some_and(|e| e.is_busy());
    updater::machine::busy_reason(
        recording,
        state.saving.load(Ordering::SeqCst),
        exporting,
        state.moving.load(Ordering::SeqCst),
    )
}

/// Right before the update's installer starts and the app exits: stops the microphone test,
/// the watcher and any recording.
pub fn before_update_exit(app: &AppHandle) {
    applog::info("closing for the update installer");
    if let Ok(state) = state(app) {
        state.mic.stop();
        state.engine.shutdown();
    }
}

fn build_tray(app: &AppHandle) -> tauri::Result<()> {
    let open = MenuItem::with_id(app, "open", "Open", true, None::<&str>)?;
    let save = MenuItem::with_id(app, "save", "Save clip", true, None::<&str>)?;
    let quit = MenuItem::with_id(app, "quit", "Quit", true, None::<&str>)?;
    let menu = Menu::with_items(app, &[&open, &save, &quit])?;
    let mut tray = TrayIconBuilder::with_id(TRAY_ID)
        .tooltip(APP_NAME)
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| match event.id.as_ref() {
            "open" => show_main_window(app),
            "save" => trigger_save(app),
            "quit" => app.exit(0),
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                show_main_window(tray.app_handle());
            }
        });
    if let Some(icon) = app.default_window_icon() {
        tray = tray.icon(icon.clone());
    }
    tray.build(app)?;
    Ok(())
}

/// `Overworld` / `Overworld — buffering <game>`.
pub fn tooltip_for(status: &RecorderStatus) -> String {
    match status {
        RecorderStatus::Buffering { game, .. } => format!("{APP_NAME} — buffering {}", game.name),
        _ => APP_NAME.to_string(),
    }
}

/// Shows a Windows notification titled "Overworld". Notifications are silent: the save
/// result has its own sound (see [`save_sound`]), which Windows does not suppress
/// during full-screen games the way it suppresses toasts.
pub(crate) fn notify(app: &AppHandle, body: &str) {
    notify_titled(app, APP_NAME, body);
}

/// A silent notification (no sound set: the toast carries `<audio silent="true"/>`).
fn notify_titled(app: &AppHandle, title: &str, body: &str) {
    let _ = app
        .notification()
        .builder()
        .title(title)
        .body(body)
        .show();
}

// ---- saving clips ----

/// What the hotkey and the tray's `Save clip` do: [`save_clip_flow`] on a thread of its
/// own. A press while a save is still running is ignored.
pub fn trigger_save(app: &AppHandle) {
    let Ok(state) = state(app) else { return };
    if state.saving.load(Ordering::SeqCst) {
        return;
    }
    let handle = app.clone();
    let _ = std::thread::Builder::new()
        .name("overworld-save".into())
        .spawn(move || {
            // A press that races another save is refused here, silently as before.
            let _ = save_clip_exclusive(&handle);
        });
}

/// [`save_clip_flow`] unless another save is running, in which case
/// [`AppError::SaveInProgress`] (and no sound or notification). The hotkey, the tray and the
/// header's Save clip button all come through here, so they never save the same moment twice.
pub fn save_clip_exclusive(app: &AppHandle) -> Result<Clip> {
    let state = state(app)?;
    run_exclusive(&state.saving, || save_clip_flow(app))
}

/// Runs `f` while holding `flag`, or returns [`AppError::SaveInProgress`] without running it
/// if the flag is already held. The flag is released afterwards whatever happens, also when
/// `f` fails or panics.
pub fn run_exclusive<T>(flag: &AtomicBool, f: impl FnOnce() -> Result<T>) -> Result<T> {
    struct Release<'a>(&'a AtomicBool);
    impl Drop for Release<'_> {
        fn drop(&mut self) {
            self.0.store(false, Ordering::SeqCst);
        }
    }
    if flag.swap(true, Ordering::SeqCst) {
        return Err(AppError::SaveInProgress);
    }
    let _release = Release(flag);
    f()
}

/// Saves the last N seconds and adds the clip to the library, then emits `clip-saved` and
/// `library-changed`, plays the save sound and shows a (silent) notification. On failure
/// emits `clip-save-failed`, plays the failure sound and shows a notification (`No game is
/// being recorded` when idle). Blocks for the length of the save; call off the main thread.
pub fn save_clip_flow(app: &AppHandle) -> Result<Clip> {
    let state = state(app);
    let sound_on = state.as_ref().map_or(true, |s| s.settings().save_sound);
    // The running game (before the save: a game that stops meanwhile still gets its card).
    let in_game = state.as_ref().ok().and_then(|s| in_game_context(app, s));
    let result = state
        .map_err(SaveFailure::NotSaved)
        .and_then(|state| save_and_add(&state));
    if let Some(wav) = save_sound(sound_on, &result) {
        if !platform::play_wav(wav) {
            applog::warn("the save sound could not be played");
        }
    }
    let shown_in_game = in_game.is_some_and(|context| {
        let (kind, title, message) = notice_content(&result);
        let notice = InGameNotice {
            id: 0,
            kind,
            title: title.to_string(),
            game_name: Some(match &result {
                Ok(clip) => clip.game_name.clone(),
                Err(_) => context.game.name.clone(),
            }),
            duration_ms: result.as_ref().ok().map(|clip| clip.duration_ms),
            message,
            theme: context.theme,
            show_ms: notice::SHOW_MS,
        };
        notice::show(app, notice, context.hwnd)
    });
    match result {
        Ok(clip) => {
            let _ = app.emit(events::CLIP_SAVED, &clip);
            let _ = app.emit(events::LIBRARY_CHANGED, ());
            if !shown_in_game {
                notify(app, &format!("Clip saved — {}", clip.game_name));
            }
            Ok(clip)
        }
        Err(failure) => {
            let message = save_failure_message(&failure);
            let _ = app.emit(
                events::CLIP_SAVE_FAILED,
                ClipSaveFailed {
                    message: message.clone(),
                },
            );
            if !shown_in_game {
                notify(app, &message);
            }
            Err(match failure {
                SaveFailure::NotSaved(e) => e,
                SaveFailure::NotAdded { .. } => AppError::Io(io::Error::other(message)),
            })
        }
    }
}

/// What the in-game card needs about the running game.
struct InGameContext {
    game: Game,
    hwnd: Option<isize>,
    theme: Theme,
}

/// The running game, its window and its theme, when the save's feedback goes to the in-game
/// card (see [`notice::route`]); `None` for a Windows notification.
fn in_game_context(app: &AppHandle, state: &AppState) -> Option<InGameContext> {
    let game = state.engine.current_game();
    let route = notice::route(
        state.settings().ingame_notification,
        game.is_some(),
        notice::ready(app),
        notice::exclusive_fullscreen(),
    );
    let game = game.filter(|_| route == Route::InGame)?;
    let live = app.try_state::<LiveTheme>().and_then(|live| lock(&live.0).clone());
    Some(InGameContext {
        hwnd: state.engine.current_target_hwnd(),
        theme: notice_theme(&game.id, live, &state.paths.theme_cache_dir),
        game,
    })
}

/// The card's theme: the live theme when it is the game's (what the main window shows), else
/// the game's cached theme, else the default theme. Never fetches.
fn notice_theme(game_id: &str, live: Option<Theme>, cache_dir: &Path) -> Theme {
    live.filter(|t| t.game_id.as_deref() == Some(game_id))
        .or_else(|| theme::cached(game_id, cache_dir))
        .unwrap_or_else(theme::default_theme)
}

/// Kind, title and short message of the in-game card for a save's outcome.
fn notice_content<T>(result: &std::result::Result<T, SaveFailure>) -> (NoticeKind, &'static str, Option<String>) {
    match result {
        Ok(_) => (NoticeKind::Saved, "Clip saved", None),
        Err(SaveFailure::NotAdded { .. }) => (
            NoticeKind::Saved,
            "Clip saved",
            Some("Not in the library yet; it appears after the next rescan.".into()),
        ),
        // The card is only used while a game is detected, so "no game" would read oddly:
        // the game is there, but its recording had not started (yet).
        Err(SaveFailure::NotSaved(AppError::NotRecording)) => {
            (NoticeKind::Failed, "Clip not saved", Some(GAME_NOT_RECORDED_MESSAGE.into()))
        }
        Err(failure) => (NoticeKind::Failed, "Clip not saved", Some(short_failure_message(failure))),
    }
}

/// The card's message when the detected game was not being recorded.
const GAME_NOT_RECORDED_MESSAGE: &str = "This game is not being recorded yet.";

/// The failure message without the "Clip not saved: " prefix the card's title already says.
fn short_failure_message(failure: &SaveFailure) -> String {
    let message = save_failure_message(failure);
    message.strip_prefix("Clip not saved: ").map(str::to_string).unwrap_or(message)
}

/// Why a save did not produce a library clip.
#[derive(Debug)]
enum SaveFailure {
    /// No clip file was written.
    NotSaved(AppError),
    /// The clip file exists at `path` but could not be added to the library.
    NotAdded { path: PathBuf, error: AppError },
}

/// Saves a clip and adds it to the library. A clips-folder move may run meanwhile:
/// - The save is tracked from before its file is written, so the journal keeps its
///   entries until the save ends.
/// - The clip is added at the place its file is now (see [`MoveJournal`]).
/// - No repoint interleaves with the add.
///
/// So the row always ends up pointing at the file.
fn save_and_add(state: &AppState) -> std::result::Result<Clip, SaveFailure> {
    let _tracking = state.journal.track_save();
    let settings = state.settings();
    let (game, mut saved) = state
        .engine
        .save_clip(&settings, &state.paths.thumbs_dir)
        .map_err(SaveFailure::NotSaved)?;
    let written = saved.path.clone();
    state.journal.with_current_path(&written, |current| {
        saved.path = current.to_path_buf();
        add_saved_clip(&state.library, &game, saved).map_err(|error| SaveFailure::NotAdded {
            path: current.to_path_buf(),
            error,
        })
    })
}

/// Adds a saved clip to the library. If a rescan already added the same file, that row is
/// completed with the clip's game and tracks (see [`Library::complete_saved_clip`]) and
/// returned instead of failing the save.
pub fn add_saved_clip(library: &Library, game: &Game, saved: SavedClip) -> Result<Clip> {
    let name = saved
        .path
        .file_stem()
        .map_or_else(|| game.name.clone(), |s| s.to_string_lossy().into_owned());
    let new_clip = NewClip {
        path: saved.path,
        game_id: game.id.clone(),
        game_name: game.name.clone(),
        name,
        created_at: saved.created_at,
        duration_ms: saved.duration_ms,
        size_bytes: saved.size_bytes,
        thumbnail_path: saved.thumbnail,
        tracks: saved.tracks,
    };
    match library.add_clip(new_clip.clone()) {
        Ok(clip) => Ok(clip),
        Err(e) => match library.complete_saved_clip(&new_clip) {
            Ok(Some(clip)) => Ok(clip),
            _ => Err(e),
        },
    }
}

/// The sound for a save's outcome, if sounds are on: our own chime whenever the clip file
/// exists (also when only adding it to the library failed: the footage is safe), our own
/// lower failure sound when no clip was written (see `chime.rs`).
fn save_sound<T>(
    sound_on: bool,
    result: &std::result::Result<T, SaveFailure>,
) -> Option<&'static [u8]> {
    sound_on.then_some(match result {
        Ok(_) | Err(SaveFailure::NotAdded { .. }) => chime::SAVED_WAV,
        Err(SaveFailure::NotSaved(_)) => chime::FAILED_WAV,
    })
}

fn save_failure_message(failure: &SaveFailure) -> String {
    match failure {
        SaveFailure::NotSaved(AppError::NotRecording) => NO_GAME_MESSAGE.to_string(),
        SaveFailure::NotSaved(AppError::RecordingOff(message)) => message.clone(),
        SaveFailure::NotSaved(AppError::ClipsDirUnavailable(dir)) if dir.as_os_str().is_empty() => {
            "Clip not saved: no clips folder is set".to_string()
        }
        SaveFailure::NotSaved(AppError::ClipsDirUnavailable(dir)) => format!(
            "Clip not saved: the clips folder {} is not available",
            dir.display()
        ),
        SaveFailure::NotSaved(other) => format!("Clip not saved: {other}"),
        SaveFailure::NotAdded { path, error } => format!(
            "Clip saved to {} but it could not be added to the library ({error}). \
             It will appear after the next rescan.",
            path.display()
        ),
    }
}

// ---- settings ----

/// Normalises allowed apps with [`normalize_exe_names`]. More than [`audio::MAX_APPS`] is
/// `InvalidInput`.
pub fn normalize_apps(apps: &[String]) -> Result<Vec<String>> {
    let out = normalize_exe_names(apps)?;
    if out.len() > audio::MAX_APPS {
        return Err(AppError::InvalidInput(format!(
            "at most {} applications can be recorded, got {}",
            audio::MAX_APPS,
            out.len()
        )));
    }
    Ok(out)
}

/// Executables in the stored form ([`settings::normalize_app`]: file name only, lowercase,
/// `.exe` appended if missing), so a pasted full path or a bare name matches; duplicates
/// are dropped (first one wins) and blank entries skipped. An entry that cannot be a
/// program's file name is `InvalidInput` naming it, never dropped silently. Used for
/// allowed apps and ignored executables.
pub fn normalize_exe_names(exes: &[String]) -> Result<Vec<String>> {
    let mut out: Vec<String> = Vec::new();
    for entry in exes.iter().filter(|e| !e.trim().is_empty()) {
        let exe = settings::normalize_app(entry).ok_or_else(|| {
            AppError::InvalidInput(format!("\"{}\" is not a program name", entry.trim()))
        })?;
        if !out.contains(&exe) {
            out.push(exe);
        }
    }
    Ok(out)
}

/// The settings `update_settings` would store: `incoming` with allowed apps and ignored
/// executables normalised, validated, and with the clips folder and setup state kept from
/// `previous` (those change only through `move_clips_dir` and `complete_setup`).
pub fn merged_settings(previous: &Settings, incoming: Settings) -> Result<Settings> {
    let mut next = incoming;
    next.clips_dir = previous.clips_dir.clone();
    next.setup_complete = previous.setup_complete;
    next.audio.allowed_apps = normalize_apps(&next.audio.allowed_apps)?;
    next.ignored_exes = normalize_exe_names(&next.ignored_exes)?;
    settings::validate(&next)?;
    Ok(next)
}

/// `previous` with the file name of `exe` added to the ignored executables (once).
pub fn with_ignored(previous: &Settings, exe: &Path) -> Result<Settings> {
    let name = exe
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .ok_or_else(|| AppError::InvalidInput(format!("{} has no file name", exe.display())))?;
    let mut next = previous.clone();
    next.ignored_exes.push(name);
    merged_settings(previous, next)
}

/// Adds the program the current game is captured from to the ignored executables, so the
/// watcher's next poll stops treating it as a game. `InvalidInput` if no game is current.
pub fn ignore_current_game(app: &AppHandle) -> Result<Settings> {
    let state = state(app)?;
    let exe = state
        .engine
        .current_target_exe()
        .ok_or_else(|| AppError::InvalidInput("No game is being recorded".into()))?;
    let _write = lock(&state.settings_write);
    let previous = state.settings();
    let next = with_ignored(&previous, &exe)?;
    applog::info(&format!("ignoring {} from now on", exe.display()));
    commit_settings(app, &state, &previous, next)
}

/// Stores new settings. A hotkey that cannot be registered fails with `HotkeyTaken`,
/// keeping the previous hotkey registered and the previous settings saved. Audio changes go
/// to the recorder (which decides whether to restart); autostart follows the setting.
///
/// Clip length applies at once: the next save uses it and the buffer keeps that much from
/// now on (`Recorder::set_clip_seconds`). A change of frame rate, height or picture quality
/// restarts a running recording with the new settings at once, clearing its buffer (see
/// [`Engine::settings_changed`]).
pub fn update_settings(app: &AppHandle, incoming: Settings) -> Result<Settings> {
    let state = state(app)?;
    let _write = lock(&state.settings_write);
    let previous = state.settings();
    let next = merged_settings(&previous, incoming)?;
    commit_settings(app, &state, &previous, next)
}

/// Registers a changed hotkey, then saves `next` to `settings_file`.
/// - If registration fails (`HotkeyTaken`), nothing is saved, and `register` itself
///   guarantees the previous hotkey stays registered.
/// - If the save fails, the previous hotkey is registered again.
///
/// `register` is [`hotkey::register`] in the app; tests pass a fake.
pub(crate) fn save_with_hotkey(
    settings_file: &Path,
    previous: &Settings,
    next: &Settings,
    register: &mut dyn FnMut(&str) -> Result<()>,
) -> Result<()> {
    let hotkey_changed = next.setup_complete
        && (!previous.setup_complete
            || hotkey::parse(&previous.hotkey).ok() != hotkey::parse(&next.hotkey).ok());
    if hotkey_changed {
        register(&next.hotkey)?;
    }
    if let Err(e) = settings::save(settings_file, next) {
        if hotkey_changed && previous.setup_complete {
            let _ = register(&previous.hotkey);
        }
        return Err(e);
    }
    Ok(())
}

/// Registers a changed hotkey, saves, publishes and applies `next` (see
/// [`save_with_hotkey`]). The only writer of `AppState::settings`. The caller holds
/// `settings_write`.
fn commit_settings(
    app: &AppHandle,
    state: &AppState,
    previous: &Settings,
    next: Settings,
) -> Result<Settings> {
    save_with_hotkey(&state.paths.settings_file, previous, &next, &mut |text| {
        hotkey::register(app, text)
    })?;
    *lock(&state.settings) = next.clone();
    state.engine.settings_changed(previous, &next);
    if next.audio != previous.audio {
        state.mic.settings_changed(&next.audio);
    }
    if next.setup_complete && (!previous.setup_complete || next.autostart != previous.autostart) {
        apply_autostart(app, next.autostart);
    }
    if let Some(dir) = &next.clips_dir {
        if previous.clips_dir.as_ref() != Some(dir) {
            allow_asset_dir(app, dir);
        }
    }
    Ok(next)
}

/// Finishes first-run setup: the clips folder must be writable; stores the folder, hotkey,
/// clip length and microphone, registers the hotkey and applies autostart.
pub fn complete_setup(
    app: &AppHandle,
    clips_dir: PathBuf,
    hotkey_text: String,
    clip_seconds: u32,
    microphone: Option<String>,
) -> Result<Settings> {
    if !settings::is_writable_dir(&clips_dir) {
        return Err(AppError::ClipsDirUnavailable(clips_dir));
    }
    let state = state(app)?;
    let saved = {
        let _write = lock(&state.settings_write);
        let previous = state.settings();
        let mut next = previous.clone();
        next.clips_dir = Some(clips_dir);
        next.hotkey = hotkey_text;
        next.clip_seconds = clip_seconds;
        next.audio.microphone = microphone;
        next.setup_complete = true;
        settings::validate(&next)?;
        commit_settings(app, &state, &previous, next)?
    };
    rescan_in_background(app);
    Ok(saved)
}

// ---- clips folder ----

/// The error for an action refused while the clips folder is being moved.
fn move_busy() -> AppError {
    AppError::InvalidInput(
        "the clips folder is already being moved; try again when that has finished".into(),
    )
}

/// Marks a clips-folder move as running; dropping it clears the mark.
struct MoveInProgress<'a>(&'a AtomicBool);

impl Drop for MoveInProgress<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

/// Switches the clips folder to `new_dir`, which must be writable. Only one move runs at
/// a time; a second one gets a busy error.
///
/// With `move_files`, the game folders move there first, file by file, with the library
/// following each file. The outcomes (success, undone, split, settings save failing) are
/// handled by [`clips_move::switch_clips_dir`]. `settings_write` is held only around the
/// settings commit, not for the file move.
///
/// A save during the move ends up in the library pointing at an existing file, in the old
/// or the new folder:
/// - its row is added at the place the journal says the file is at that moment;
/// - repoints cannot interleave with that add (see [`save_and_add`]);
/// - rescans are skipped while the move runs.
pub fn move_clips_dir(app: &AppHandle, new_dir: PathBuf, move_files: bool) -> Result<Settings> {
    if !settings::is_writable_dir(&new_dir) {
        return Err(AppError::ClipsDirUnavailable(new_dir));
    }
    let state = state(app)?;
    if app.try_state::<Editor>().is_some_and(|e| e.is_busy()) {
        return Err(AppError::InvalidInput(editor::MOVE_WHILE_EXPORTING_MESSAGE.into()));
    }
    if state.moving.swap(true, Ordering::SeqCst) {
        return Err(move_busy());
    }
    let _moving = MoveInProgress(&state.moving);
    // Waits for a rescan in progress; rescans started from now on are skipped.
    let _no_rescans = lock(&state.scan_or_move);

    let old_dir = state.settings().clips_dir;
    if old_dir
        .as_deref()
        .is_some_and(|old| same_path(old, &new_dir))
    {
        return Ok(state.settings());
    }
    let ops = LibraryMoves(&state.library);
    let ffmpeg = ffmpeg_path();
    let mut commit = |dir: &Path| {
        let _write = lock(&state.settings_write);
        let previous = state.settings();
        let mut next = previous.clone();
        next.clips_dir = Some(dir.to_path_buf());
        commit_settings(app, &state, &previous, next)
    };
    let mut rescan = |dir: &Path| {
        clips_move::rescan_with_repairs(&state.library, &state.pending, &ops, dir, |p| {
            probe_clip_file(&ffmpeg, p)
        })
    };
    let result = clips_move::switch_clips_dir(
        SwitchDeps {
            ops: &ops,
            journal: &state.journal,
            pending: &state.pending,
            commit: &mut commit,
            rescan: &mut rescan,
        },
        old_dir.as_deref(),
        &new_dir,
        move_files,
    );
    allow_library_dirs(app, &state);
    let _ = app.emit(events::LIBRARY_CHANGED, ());
    result
}

// ---- library ----

/// Runs a library change and emits `library-changed` if it succeeded.
pub fn change_library<T>(app: &AppHandle, f: impl FnOnce(&Library) -> Result<T>) -> Result<T> {
    let state = state(app)?;
    let result = f(&state.library)?;
    let _ = app.emit(events::LIBRARY_CHANGED, ());
    Ok(result)
}

/// Deletes a clip (its file goes to the Recycle Bin). For a clip still waiting to be
/// matched to its file after a failed move, that file goes too (see
/// [`clips_move::delete_clip`]). Like every other user of the pending repairs, it holds
/// `scan_or_move`: it waits for a rescan, but during a clips-folder move it is refused as
/// busy rather than waiting for the copy.
pub fn delete_clip(app: &AppHandle, id: i64) -> Result<()> {
    refuse_if_exporting(app, id)?;
    let state = state(app)?;
    let _no_scans_or_moves = no_scans_or_moves(&state.scan_or_move, &state.moving)?;
    clips_move::delete_clip(&state.library, &state.pending, id, recycle)?;
    if let Some(clip_editor) = app.try_state::<Editor>() {
        clip_editor.clip_deleted(id);
    }
    let _ = app.emit(events::LIBRARY_CHANGED, ());
    Ok(())
}

/// Moves a file to the Recycle Bin (undo allowed).
fn recycle(path: &Path) -> Result<()> {
    trash::delete(path).map_err(|e| AppError::Io(io::Error::other(e.to_string())))
}

/// Refuses a change to clip `id` while it is being exported (ffmpeg has its file open,
/// and the export may replace it).
fn refuse_if_exporting(app: &AppHandle, id: i64) -> Result<()> {
    if app.try_state::<Editor>().is_some_and(|e| e.is_exporting(id)) {
        return Err(AppError::InvalidInput(editor::CLIP_EXPORTING_MESSAGE.into()));
    }
    Ok(())
}

/// Takes `scan_or_move` like [`no_scans_or_moves`], but waits for a clips-folder move too,
/// for up to `limit` (then the move's busy error). For finishing an export, whose render
/// must not be thrown away because a move is still copying. While it waits, `waiting` is
/// called about once a second, and it gives up with the cancelled error as soon as
/// `cancelled` says so.
fn scans_and_moves_done<'a>(
    scan_or_move: &'a Mutex<()>,
    limit: std::time::Duration,
    cancelled: &dyn Fn() -> bool,
    waiting: &mut dyn FnMut(),
) -> Result<MutexGuard<'a, ()>> {
    let started = std::time::Instant::now();
    let mut told = None::<std::time::Instant>;
    loop {
        match scan_or_move.try_lock() {
            Ok(guard) => return Ok(guard),
            Err(std::sync::TryLockError::Poisoned(p)) => return Ok(p.into_inner()),
            Err(std::sync::TryLockError::WouldBlock) => {}
        }
        if cancelled() {
            return Err(AppError::InvalidInput(editor::export::CANCELLED_MESSAGE.into()));
        }
        if started.elapsed() >= limit {
            return Err(move_busy());
        }
        if told.is_none_or(|t| t.elapsed() >= std::time::Duration::from_secs(1)) {
            told = Some(std::time::Instant::now());
            waiting();
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
}

/// Takes `scan_or_move` for a change to a clip's file or row: waits for a rescan (they are
/// short), but while a clips-folder move runs (`moving`) refuses with the move's busy error
/// rather than waiting for the copy.
fn no_scans_or_moves<'a>(
    scan_or_move: &'a Mutex<()>,
    moving: &AtomicBool,
) -> Result<MutexGuard<'a, ()>> {
    loop {
        match scan_or_move.try_lock() {
            Ok(guard) => return Ok(guard),
            Err(std::sync::TryLockError::Poisoned(p)) => return Ok(p.into_inner()),
            Err(std::sync::TryLockError::WouldBlock) if moving.load(Ordering::SeqCst) => {
                return Err(move_busy());
            }
            Err(std::sync::TryLockError::WouldBlock) => {
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
        }
    }
}

/// Renames a clip (its file first, then its library entry; see `Library::rename_clip`).
/// Refused as busy during a clips-folder move, like [`delete_clip`].
pub fn rename_clip(app: &AppHandle, id: i64, name: &str) -> Result<Clip> {
    refuse_if_exporting(app, id)?;
    let state = state(app)?;
    let _no_scans_or_moves = no_scans_or_moves(&state.scan_or_move, &state.moving)?;
    change_library(app, |library| library.rename_clip(id, name))
}

/// Rebuilds the clip's mix track with the bundled ffmpeg, then records the new selection.
/// Refused as busy during a clips-folder move, like [`delete_clip`] (the move would copy
/// the file while it is rewritten).
pub fn set_clip_mix(app: &AppHandle, id: i64, tracks: &[u32]) -> Result<Clip> {
    refuse_if_exporting(app, id)?;
    let ffmpeg = ffmpeg_path();
    let state = state(app)?;
    let _no_scans_or_moves = no_scans_or_moves(&state.scan_or_move, &state.moving)?;
    change_library(app, |library| {
        library.set_mix(id, tracks, |clip, labels, mix| {
            recorder::remix_clip(&ffmpeg, clip, labels, mix)
        })
    })
}

// ---- editor ----

fn clip_editor(app: &AppHandle) -> Result<State<'_, Editor>> {
    app.try_state::<Editor>()
        .ok_or_else(|| AppError::Io(io::Error::other("the app is still starting")))
}

/// The clip's preview media and fitting draft (see `Editor::open`).
pub fn editor_open(app: &AppHandle, id: i64) -> Result<EditorMedia> {
    let clip = state(app)?.library.get(id)?;
    clip_editor(app)?.open(&ffmpeg_path(), &clip)
}

pub fn editor_close(app: &AppHandle, clip_id: i64) -> Result<()> {
    clip_editor(app)?.close(clip_id);
    Ok(())
}

pub fn editor_save_draft(app: &AppHandle, project: &EditProject) -> Result<()> {
    // Only for clips in the library.
    state(app)?.library.get(project.clip_id)?;
    clip_editor(app)?.save_draft(project)
}

pub fn editor_discard_draft(app: &AppHandle, clip_id: i64) -> Result<()> {
    clip_editor(app)?.discard_draft(clip_id);
    Ok(())
}

pub fn editor_cancel_export(app: &AppHandle, ticket: u64) -> Result<()> {
    clip_editor(app)?.cancel_export(ticket);
    Ok(())
}

/// How long a finished export waits for a clips-folder move (started before the export)
/// to end before giving up.
const FINISH_WAIT: std::time::Duration = std::time::Duration::from_secs(30 * 60);

/// The encoder an export uses: the recorder's (with its CPU fallback and rate-control
/// mode) at the user's quality setting; the CPU at constant bitrate while no encoder has
/// been chosen yet.
fn export_encoder(state: &AppState) -> EncoderChoice {
    let (encoder, rate_control) = state
        .recorder()
        .map(Recorder::encoder_choice)
        .unwrap_or((VideoEncoder::Cpu, RateControl::Constant));
    EncoderChoice { encoder, rate_control, bitrate: state.settings().bitrate }
}

/// Exports an edit: renders it (progress as `editor-export-progress` events), then puts it
/// in the library as a new clip or in place of the original (see `editor::export::finish`)
/// under the same guard as deletes and renames (waiting for a clips-folder move to end;
/// while an export runs, new moves and changes to the exported clip are refused). Emits `library-changed` whenever the library may have changed, also when
/// finishing failed after keeping the edit as a new clip.
pub fn editor_export(app: &AppHandle, project: &EditProject, name: &str, replace: bool, ticket: u64) -> Result<Clip> {
    let state = state(app)?;
    let clip_editor = clip_editor(app)?;
    if state.moving.load(Ordering::SeqCst) {
        return Err(AppError::InvalidInput(editor::MOVE_RUNNING_MESSAGE.into()));
    }
    let clip = state.library.get(project.clip_id)?;
    let ffmpeg = ffmpeg_path();
    let emit = |progress: editor::ExportProgress| {
        let _ = app.emit(editor::EXPORT_PROGRESS_EVENT, progress);
    };
    clip_editor.export(ticket, &ffmpeg, &clip, project, export_encoder(&state), &emit, |mut rendered| {
        // Before the guard: ffmpeg may take a while.
        rendered.make_thumbnail(&ffmpeg, &state.paths.thumbs_dir, name);
        // A move that was already running when the export started: wait for it (it can be
        // cancelled), telling the dialog it is still working, just short of done.
        let mut waiting = || {
            emit(editor::ExportProgress { clip_id: clip.id, fraction: 0.999, eta_s: None });
        };
        let _no_scans_or_moves = scans_and_moves_done(
            &state.scan_or_move,
            FINISH_WAIT,
            &|| clip_editor.cancel_requested(),
            &mut waiting,
        )?;
        let context = FinishContext {
            library: &state.library,
            ffmpeg: &ffmpeg,
            thumbs_dir: &state.paths.thumbs_dir,
            recycle: &recycle,
            cancelled: &|| clip_editor.cancel_requested(),
        };
        let finished = editor::export::finish(rendered, name, replace, &context);
        let _ = app.emit(events::LIBRARY_CHANGED, ());
        finished
    })
}

/// Reconciles the library with the clips folder; emits `library-changed` if it changed.
/// Without a clips folder there is nothing to scan. While the clips folder is being moved
/// the rescan is skipped (the move rescans when it ends) and the clips are listed as they
/// are. While a failed move still has repairs outstanding, the rescan is refused with an
/// error the UI shows (background rescans only log it).
pub fn rescan_library(app: &AppHandle) -> Result<Vec<Clip>> {
    let state = state(app)?;
    let gate = match state.scan_or_move.try_lock() {
        Ok(guard) => Some(guard),
        Err(std::sync::TryLockError::Poisoned(p)) => Some(p.into_inner()),
        Err(std::sync::TryLockError::WouldBlock) => None,
    };
    if let (Some(_gate), Some(dir)) = (gate, state.settings().clips_dir) {
        let ffmpeg = ffmpeg_path();
        let ops = LibraryMoves(&state.library);
        if clips_move::rescan_with_repairs(&state.library, &state.pending, &ops, &dir, |p| {
            probe_clip_file(&ffmpeg, p)
        })? {
            let _ = app.emit(events::LIBRARY_CHANGED, ());
        }
    }
    allow_library_dirs(app, &state);
    prune_drafts(app, &state);
    state.library.list_clips()
}

/// Removes editor drafts of clips that are no longer in the library.
fn prune_drafts(app: &AppHandle, state: &AppState) {
    let (Some(clip_editor), Ok(clips)) = (app.try_state::<Editor>(), state.library.list_clips()) else {
        return;
    };
    let ids: std::collections::HashSet<i64> = clips.iter().map(|c| c.id).collect();
    clip_editor.prune_drafts(|id| ids.contains(&id));
}

fn rescan_in_background(app: &AppHandle) {
    let handle = app.clone();
    let _ = std::thread::Builder::new()
        .name("overworld-rescan".into())
        .spawn(move || {
            if let Err(e) = rescan_library(&handle) {
                applog::warn(&format!("library rescan failed: {e}"));
            }
        });
}

/// Shows the clip's file selected in Explorer.
pub fn reveal_clip(app: &AppHandle, id: i64) -> Result<()> {
    use std::os::windows::process::CommandExt;
    let clip = state(app)?.library.get(id)?;
    if !clip.path.try_exists()? {
        return Err(AppError::Io(io::Error::new(
            io::ErrorKind::NotFound,
            format!("{} no longer exists", clip.path.display()),
        )));
    }
    let explorer = std::env::var_os("WINDIR")
        .map_or_else(|| PathBuf::from(r"C:\Windows"), PathBuf::from)
        .join("explorer.exe");
    // Explorer wants `/select,"<path>"` as one raw argument.
    Command::new(explorer)
        .raw_arg(format!("/select,\"{}\"", clip.path.display()))
        .spawn()?;
    Ok(())
}

// ---- status, theme, devices, about ----

pub fn status(app: &AppHandle) -> Result<RecorderStatus> {
    Ok(state(app)?.engine.status())
}

/// The current game's theme (cached, else fetched; never alongside another fetch of that
/// game), a cached theme for another game, or the default theme.
pub async fn theme(app: &AppHandle, game_id: Option<String>) -> Result<Theme> {
    let Some(game_id) = game_id else {
        return Ok(theme::default_theme());
    };
    let (current, cache_dir, engine) = {
        let state = state(app)?;
        let current = state.engine.current_game().filter(|g| g.id == game_id);
        (current, state.paths.theme_cache_dir.clone(), state.engine.clone())
    };
    match current {
        // Through the engine, so it never runs alongside the engine's fetch of this game.
        Some(game) => blocking(move || Ok(engine.theme_for_game(&game))).await,
        None => Ok(theme::cached(&game_id, &cache_dir).unwrap_or_else(theme::default_theme)),
    }
}

/// Shows the folder picker without blocking any thread; `None` if cancelled.
pub async fn pick_folder(app: &AppHandle) -> Result<Option<PathBuf>> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    let mut dialog = app.dialog().file();
    if let Some(window) = app.get_webview_window(MAIN_WINDOW) {
        dialog = dialog.set_parent(&window);
    }
    dialog.pick_folder(move |picked| {
        let _ = tx.send(picked);
    });
    let picked = rx.await.ok().flatten();
    picked
        .map(|p| {
            p.into_path()
                .map_err(|e| AppError::InvalidInput(format!("unusable folder: {e}")))
        })
        .transpose()
}

pub fn about(app: &AppHandle) -> Result<About> {
    let settings = state(app)?.settings();
    let (capture, _) =
        platform::modes_for_build(platform::windows_build(), settings.force_legacy_capture);
    Ok(About {
        app_version: app.package_info().version.to_string(),
        ffmpeg_version: ffmpeg_version(&ffmpeg_path()).unwrap_or_else(|| {
            format!("{FFMPEG_PINNED_VERSION} (expected; the bundled ffmpeg could not be run)")
        }),
        ffmpeg_license: ffmpeg_license_text(app.path().resource_dir().ok().as_deref()),
        ffmpeg_source_url: FFMPEG_SOURCE_URL.to_string(),
        app_license: APP_LICENSE.to_string(),
        legacy_capture: capture == CaptureMode::Monitor,
    })
}

/// The ffmpeg licence text shown in About: the bundled `FFMPEG-LICENSE.txt` (the LICENSE
/// file of the pinned build) under `resource_dir`, the app's resource folder. If it cannot
/// be read, a short notice naming the licence, the missing file and the source.
pub fn ffmpeg_license_text(resource_dir: Option<&Path>) -> String {
    resource_dir
        .and_then(|dir| fs::read_to_string(dir.join(FFMPEG_LICENSE_RESOURCE)).ok())
        .unwrap_or_else(|| {
            format!(
                "FFmpeg is licensed under the GNU Lesser General Public License, version 3 \
                 (LGPL v3). Overworld runs an unmodified LGPL build of FFmpeg as a separate \
                 program. The full licence text (FFMPEG-LICENSE.txt) could not be read from \
                 the installation; see https://www.gnu.org/licenses/lgpl-3.0.txt. FFmpeg \
                 source: {FFMPEG_SOURCE_URL}"
            )
        })
}

/// Runs the bundled ffmpeg with no console window and returns its output.
fn run_ffmpeg(ffmpeg: &Path, args: &[String]) -> Option<std::process::Output> {
    use std::os::windows::process::CommandExt;
    use windows::Win32::System::Threading::CREATE_NO_WINDOW;
    Command::new(ffmpeg)
        .args(args)
        .stdin(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW.0)
        .output()
        .ok()
}

fn ffmpeg_version(ffmpeg: &Path) -> Option<String> {
    let output = run_ffmpeg(ffmpeg, &["-hide_banner".into(), "-version".into()])?;
    parse_ffmpeg_version(&String::from_utf8_lossy(&output.stdout))
}

/// `"n9.1-7-g..."` from `ffmpeg -version`'s first line `ffmpeg version <v> Copyright ...`.
pub fn parse_ffmpeg_version(stdout: &str) -> Option<String> {
    stdout
        .lines()
        .next()?
        .strip_prefix("ffmpeg version ")?
        .split_whitespace()
        .next()
        .map(str::to_string)
}

/// How long a rescan's `ffmpeg -i` of one file may take before it is killed and the file
/// counts as unreadable (the rescan goes on with the next file).
const RESCAN_PROBE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);

/// A clip's duration and, for an Overworld clip, its source track titles, from one
/// `ffmpeg -i` (used when a rescan finds a new file). Unreadable, or not done within
/// [`RESCAN_PROBE_TIMEOUT`]: no duration and no tracks.
fn probe_clip_file(ffmpeg: &Path, clip: &Path) -> FileProbe {
    match recorder::child::run(ffmpeg, &probe_titles_args(clip), None, RESCAN_PROBE_TIMEOUT) {
        Ok(output) => probe_from_stderr(&output.stderr),
        Err(e) => {
            applog::warn(&format!("cannot read {}: {e}", clip.display()));
            FileProbe::default()
        }
    }
}

/// [`FileProbe`] from `ffmpeg -i` stderr.
fn probe_from_stderr(stderr: &str) -> FileProbe {
    FileProbe {
        duration_ms: parse_duration_ms(stderr),
        track_titles: clip_track_titles(stderr),
    }
}

/// Milliseconds from the `Duration: HH:MM:SS.cc` line of `ffmpeg -i` stderr.
pub fn parse_duration_ms(stderr: &str) -> Option<i64> {
    let value = stderr
        .lines()
        .find_map(|l| l.trim().strip_prefix("Duration: "))?
        .split(',')
        .next()?
        .trim();
    let mut parts = value.split(':');
    let (h, m, s) = (parts.next()?, parts.next()?, parts.next()?);
    let seconds =
        h.parse::<f64>().ok()? * 3600.0 + m.parse::<f64>().ok()? * 60.0 + s.parse::<f64>().ok()?;
    Some((seconds * 1000.0).round() as i64)
}

#[cfg(test)]
mod save_guard_tests {
    use super::*;
    use std::sync::atomic::AtomicBool;

    #[test]
    fn a_second_save_while_one_runs_is_refused_without_running() {
        let flag = AtomicBool::new(true);
        let mut ran = false;
        let result: Result<()> = run_exclusive(&flag, || {
            ran = true;
            Ok(())
        });
        assert!(matches!(result, Err(AppError::SaveInProgress)));
        assert!(!ran);
        assert!(flag.load(Ordering::SeqCst), "the running save still owns the flag");
    }

    #[test]
    fn the_flag_is_held_during_the_save_and_released_after_success() {
        let flag = AtomicBool::new(false);
        let result = run_exclusive(&flag, || {
            assert!(flag.load(Ordering::SeqCst));
            Ok(7)
        });
        assert_eq!(result.unwrap(), 7);
        assert!(!flag.load(Ordering::SeqCst));
    }

    #[test]
    fn the_flag_is_released_after_a_failed_save() {
        let flag = AtomicBool::new(false);
        let result: Result<()> = run_exclusive(&flag, || Err(AppError::NotRecording));
        assert!(matches!(result, Err(AppError::NotRecording)));
        assert!(!flag.load(Ordering::SeqCst));
        assert!(run_exclusive(&flag, || Ok(())).is_ok(), "the next save may run");
    }

    #[test]
    fn the_flag_is_released_if_the_save_panics() {
        let flag = AtomicBool::new(false);
        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _: Result<()> = run_exclusive(&flag, || panic!("save blew up (expected by this test)"));
        }));
        assert!(outcome.is_err());
        assert!(!flag.load(Ordering::SeqCst));
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn finishing_waits_for_a_move_and_can_be_cancelled_meanwhile() {
        use std::sync::atomic::AtomicBool;
        let gate = Mutex::new(());
        // Free: taken at once, nobody told to wait.
        let mut told = 0;
        drop(super::scans_and_moves_done(&gate, std::time::Duration::from_secs(5), &|| false, &mut || told += 1).unwrap());
        assert_eq!(told, 0);
        // Held by a move: the dialog hears about the wait; a cancel ends it.
        let held = gate.lock().unwrap();
        let cancel = AtomicBool::new(false);
        let mut told = 0;
        let started = std::time::Instant::now();
        let result = super::scans_and_moves_done(
            &gate,
            std::time::Duration::from_secs(60),
            &|| started.elapsed() > std::time::Duration::from_millis(1500) || cancel.load(Ordering::SeqCst),
            &mut || told += 1,
        );
        let err = result.err().unwrap();
        assert!(err.message().starts_with(crate::editor::export::CANCELLED_PREFIX), "{err}");
        assert!(told >= 2, "told {told} times");
        // Without a cancel it gives up at the limit with the move's busy error.
        let err = super::scans_and_moves_done(&gate, std::time::Duration::from_millis(200), &|| false, &mut || {}).err().unwrap();
        assert!(!err.message().contains("export-cancelled"));
        drop(held);
    }

    use super::*;
    use crate::types::{AudioSettings, ClipTrack, GameSource, VideoEncoder};

    fn game() -> Game {
        Game {
            id: "steam:1145360".into(),
            name: "Hades".into(),
            install_dir: PathBuf::from(r"C:\Games\Hades"),
            source: GameSource::Steam,
            steam_app_id: Some(1145360),
        }
    }

    fn saved(path: &Path) -> SavedClip {
        SavedClip {
            path: path.to_path_buf(),
            thumbnail: None,
            duration_ms: 30_000,
            size_bytes: 1234,
            created_at: 1_765_000_000,
            tracks: vec![
                ClipTrack {
                    index: 1,
                    label: "Game".into(),
                    in_mix: true,
                },
                ClipTrack {
                    index: 2,
                    label: "Microphone".into(),
                    in_mix: true,
                },
            ],
        }
    }

    fn clip_file(dir: &Path, folder: &str, name: &str) -> PathBuf {
        let folder = dir.join(folder);
        fs::create_dir_all(&folder).unwrap();
        let path = folder.join(name);
        fs::write(&path, b"mp4").unwrap();
        path
    }

    #[test]
    fn paths_live_under_data_and_temp() {
        let p = AppPaths::under(Path::new(r"C:\Data"), Path::new(r"C:\Temp"));
        assert_eq!(p.settings_file, PathBuf::from(r"C:\Data\settings.json"));
        assert_eq!(p.db_file, PathBuf::from(r"C:\Data\library.db"));
        assert_eq!(p.thumbs_dir, PathBuf::from(r"C:\Data\thumbs"));
        assert_eq!(p.theme_cache_dir, PathBuf::from(r"C:\Data\theme-cache"));
        assert_eq!(p.encoder_cache, PathBuf::from(r"C:\Data\encoder.json"));
        assert_eq!(p.buffer_root, PathBuf::from(r"C:\Temp\overworld-buffer"));
        assert_eq!(
            p.pending_repoints,
            PathBuf::from(r"C:\Data\pending-repoints.json")
        );
        assert_eq!(
            p.move_marker,
            PathBuf::from(r"C:\Data\move-in-progress.json")
        );
    }

    #[test]
    fn detection_switch_is_on_only_when_set_to_something_other_than_zero() {
        assert!(!detection_disabled(None));
        assert!(!detection_disabled(Some(OsString::new())));
        assert!(!detection_disabled(Some(OsString::from("0"))));
        assert!(detection_disabled(Some(OsString::from("1"))));
    }

    #[test]
    fn data_dir_override_is_used_when_set_and_not_empty() {
        assert_eq!(
            data_dir_override(Some(r"C:\Temp\ow-smoke".into())),
            Some(PathBuf::from(r"C:\Temp\ow-smoke"))
        );
        assert_eq!(data_dir_override(Some("".into())), None);
        assert_eq!(data_dir_override(None), None);
    }

    #[test]
    fn overridden_data_dir_also_holds_the_buffer() {
        let p = AppPaths::for_data_dir(Path::new(r"C:\Temp\ow"), true);
        assert_eq!(p.settings_file, PathBuf::from(r"C:\Temp\ow\settings.json"));
        assert_eq!(p.buffer_root, PathBuf::from(r"C:\Temp\ow\overworld-buffer"));
        let normal = AppPaths::for_data_dir(Path::new(r"C:\Data"), false);
        assert_eq!(normal.buffer_root, std::env::temp_dir().join("overworld-buffer"));
    }

    #[test]
    fn hotkey_is_registered_at_startup_only_after_setup() {
        let mut s = Settings::default();
        assert_eq!(startup_hotkey(&s), None);
        s.setup_complete = true;
        s.hotkey = "Ctrl+F9".into();
        assert_eq!(startup_hotkey(&s), Some("Ctrl+F9"));
    }

    #[test]
    fn completing_setup_registers_the_hotkey_even_if_unchanged() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("settings.json");
        let previous = Settings::default();
        let next = Settings {
            setup_complete: true,
            ..previous.clone()
        };
        let mut calls = Vec::new();
        save_with_hotkey(&file, &previous, &next, &mut |h| {
            calls.push(h.to_string());
            Ok(())
        })
        .unwrap();
        assert_eq!(calls, vec!["Ctrl+Shift+F8".to_string()]);
        assert!(settings::load(&file).setup_complete);
    }

    #[test]
    fn ffmpeg_is_the_dev_sidecar_in_debug_builds() {
        let path = ffmpeg_path();
        assert!(path.is_absolute());
        assert!(
            path.ends_with("binaries/ffmpeg-x86_64-pc-windows-msvc.exe"),
            "{path:?}"
        );
    }

    #[test]
    fn saved_clip_is_added_with_its_tracks() {
        let dir = tempfile::tempdir().unwrap();
        let path = clip_file(dir.path(), "Hades", "Hades 2026-12-13 10-00-00.mp4");
        let library = Library::open_in_memory().unwrap();
        let clip = add_saved_clip(&library, &game(), saved(&path)).unwrap();
        assert_eq!(clip.name, "Hades 2026-12-13 10-00-00");
        assert_eq!(clip.game_id, "steam:1145360");
        assert_eq!(clip.tracks.len(), 2);
        assert_eq!(clip.duration_ms, 30_000);
    }

    #[test]
    fn clip_already_added_by_a_rescan_is_returned_not_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let path = clip_file(dir.path(), "Hades", "Hades 2026-12-13 10-00-00.mp4");
        let library = Library::open_in_memory().unwrap();
        assert!(library.rescan(dir.path(), |_| Some(30_000)).unwrap());
        let existing = library.list_clips().unwrap();
        assert!(existing[0].tracks.is_empty());
        let clip = add_saved_clip(&library, &game(), saved(&path)).unwrap();
        assert_eq!(clip.id, existing[0].id);
        assert_eq!(library.list_clips().unwrap().len(), 1);
        // Completed so the mix can be changed later.
        assert_eq!(clip.tracks.len(), 2);
        assert_eq!(clip.game_id, "steam:1145360");
    }

    fn file_settings(dir: &Path, hotkey: &str) -> (PathBuf, Settings) {
        let file = dir.join("settings.json");
        let s = Settings {
            setup_complete: true,
            hotkey: hotkey.into(),
            ..Settings::default()
        };
        settings::save(&file, &s).unwrap();
        (file, s)
    }

    #[test]
    fn taken_hotkey_saves_nothing_and_registers_nothing_else() {
        let dir = tempfile::tempdir().unwrap();
        let (file, previous) = file_settings(dir.path(), "Alt+F10");
        let next = Settings {
            hotkey: "Ctrl+F9".into(),
            clip_seconds: 90,
            ..previous.clone()
        };
        let mut calls = Vec::new();
        let result = save_with_hotkey(&file, &previous, &next, &mut |h| {
            calls.push(h.to_string());
            Err(AppError::HotkeyTaken(h.to_string()))
        });
        assert!(
            matches!(result, Err(AppError::HotkeyTaken(_))),
            "{result:?}"
        );
        // Only the new key was tried; `hotkey::register` leaves the previous one registered
        // when it fails, and nothing here unregisters it.
        assert_eq!(calls, vec!["Ctrl+F9".to_string()]);
        assert_eq!(settings::load(&file), previous, "saved settings unchanged");
    }

    #[test]
    fn failed_save_registers_the_previous_hotkey_again() {
        let dir = tempfile::tempdir().unwrap();
        let (_, previous) = file_settings(dir.path(), "Alt+F10");
        // A folder where the file should be: the save fails.
        let unwritable = dir.path().join("as-folder");
        fs::create_dir_all(unwritable.join("x")).unwrap();
        let next = Settings {
            hotkey: "Ctrl+F9".into(),
            ..previous.clone()
        };
        let mut calls = Vec::new();
        let result = save_with_hotkey(&unwritable, &previous, &next, &mut |h| {
            calls.push(h.to_string());
            Ok(())
        });
        assert!(result.is_err());
        assert_eq!(calls, vec!["Ctrl+F9".to_string(), "Alt+F10".to_string()]);
    }

    #[test]
    fn unchanged_hotkey_is_not_registered_again() {
        let dir = tempfile::tempdir().unwrap();
        let (file, previous) = file_settings(dir.path(), "Alt+F10");
        let next = Settings {
            hotkey: "alt+f10".into(),
            clip_seconds: 60,
            ..previous.clone()
        };
        let mut calls = 0;
        save_with_hotkey(&file, &previous, &next, &mut |_| {
            calls += 1;
            Ok(())
        })
        .unwrap();
        assert_eq!(calls, 0);
        assert_eq!(settings::load(&file).clip_seconds, 60);
    }

    #[test]
    fn apps_are_normalised_deduplicated_and_capped() {
        let apps: Vec<String> = ["Discord.exe", r"C:\x\discord.EXE", "  ", "obs64", "OBS64.exe"]
            .map(String::from)
            .to_vec();
        assert_eq!(
            normalize_apps(&apps).unwrap(),
            vec!["discord.exe".to_string(), "obs64.exe".to_string()]
        );
        let many: Vec<String> = (0..7).map(|i| format!("app{i}.exe")).collect();
        assert!(matches!(
            normalize_apps(&many),
            Err(AppError::InvalidInput(_))
        ));
        assert_eq!(normalize_apps(&many[..6]).unwrap().len(), 6);
    }

    #[test]
    fn an_entry_that_is_not_a_program_name_is_rejected_not_dropped() {
        for bad in [".exe", r"C:\Apps\", "a?b"] {
            let incoming = Settings { ignored_exes: vec![bad.into()], ..Settings::default() };
            let err = merged_settings(&Settings::default(), incoming).unwrap_err();
            assert!(
                matches!(&err, AppError::InvalidInput(m) if m.contains(bad.trim())),
                "{bad}: {err:?}"
            );
            let mut incoming = Settings::default();
            incoming.audio.allowed_apps = vec![bad.into()];
            assert!(merged_settings(&Settings::default(), incoming).is_err(), "{bad}");
        }
    }

    #[test]
    fn update_keeps_clips_dir_and_setup_state() {
        let previous = Settings {
            setup_complete: true,
            clips_dir: Some(PathBuf::from(r"D:\Clips")),
            ..Settings::default()
        };
        let incoming = Settings {
            setup_complete: false,
            clips_dir: Some(PathBuf::from(r"E:\Elsewhere")),
            clip_seconds: 60,
            audio: AudioSettings {
                allowed_apps: vec!["Discord.EXE".into(), "discord.exe".into()],
                ..AudioSettings::default()
            },
            ..Settings::default()
        };
        let next = merged_settings(&previous, incoming).unwrap();
        assert!(next.setup_complete);
        assert_eq!(next.clips_dir, previous.clips_dir);
        assert_eq!(next.clip_seconds, 60);
        assert_eq!(next.audio.allowed_apps, vec!["discord.exe".to_string()]);
    }

    #[test]
    fn ignored_executables_are_stored_as_file_names() {
        let incoming = Settings {
            ignored_exes: [r"C:\Games\X\Launcher.EXE", "launcher.exe", " crash.exe ", "", "Overlay"]
                .map(String::from)
                .to_vec(),
            ..Settings::default()
        };
        let next = merged_settings(&Settings::default(), incoming).unwrap();
        assert_eq!(
            next.ignored_exes,
            vec!["launcher.exe".to_string(), "crash.exe".to_string(), "overlay.exe".to_string()]
        );
    }

    #[test]
    fn ignoring_a_program_adds_its_file_name_once() {
        let previous = Settings { ignored_exes: vec!["a.exe".into()], ..Settings::default() };
        let next = with_ignored(&previous, Path::new(r"D:\Steam\common\Tool\Overlay.exe")).unwrap();
        assert_eq!(next.ignored_exes, vec!["a.exe".to_string(), "overlay.exe".to_string()]);
        let again = with_ignored(&next, Path::new(r"C:\elsewhere\OVERLAY.EXE")).unwrap();
        assert_eq!(again.ignored_exes, next.ignored_exes);
    }

    #[test]
    fn update_rejects_invalid_values() {
        let previous = Settings::default();
        let bad_hotkey = Settings {
            hotkey: "S".into(),
            ..Settings::default()
        };
        assert!(matches!(
            merged_settings(&previous, bad_hotkey),
            Err(AppError::InvalidInput(_))
        ));
        let bad_length = Settings {
            clip_seconds: 5,
            ..Settings::default()
        };
        assert!(merged_settings(&previous, bad_length).is_err());
    }

    #[test]
    fn tooltip_names_the_buffered_game() {
        assert_eq!(tooltip_for(&RecorderStatus::Idle), "Overworld");
        let buffering = RecorderStatus::Buffering {
            game: game(),
            encoder: VideoEncoder::Nvenc,
            audio: true,
            mic_live: false,
            missing_audio: vec![],
        };
        assert_eq!(tooltip_for(&buffering), "Overworld — buffering Hades");
    }

    #[test]
    fn failure_messages() {
        assert_eq!(
            save_failure_message(&SaveFailure::NotSaved(AppError::NotRecording)),
            "No game is being recorded"
        );
        let unavailable = save_failure_message(&SaveFailure::NotSaved(
            AppError::ClipsDirUnavailable(PathBuf::from(r"E:\Clips")),
        ));
        assert!(unavailable.starts_with("Clip not saved"), "{unavailable}");
        assert!(unavailable.contains(r"E:\Clips"));
        let not_added = save_failure_message(&SaveFailure::NotAdded {
            path: PathBuf::from(r"E:\Clips\Hades\Hades 1.mp4"),
            error: AppError::InvalidInput("database is locked".into()),
        });
        assert!(!not_added.contains("not saved"), "{not_added}");
        assert!(not_added.contains(r"saved to E:\Clips\Hades\Hades 1.mp4"));
        assert!(not_added.contains("could not be added to the library"));
        assert!(not_added.contains("next rescan"));
    }

    fn clip_at(path: &str) -> Clip {
        Clip {
            id: 1,
            path: PathBuf::from(path),
            game_id: "steam:1".into(),
            game_name: "Hades".into(),
            name: "x".into(),
            created_at: 0,
            duration_ms: 0,
            size_bytes: 0,
            thumbnail_path: None,
            tags: Vec::new(),
            tracks: Vec::new(),
        }
    }

    #[test]
    fn playable_folders_are_the_existing_parents_of_the_clips_game_folders() {
        let clips = [
            clip_at(r"D:\Clips\Hades\a.mp4"),
            clip_at(r"D:\Clips\Halo\b.mp4"),
            clip_at(r"d:\clips\Hades\c.mp4"),
            clip_at(r"E:\Old clips\Hades\d.mp4"),
            clip_at(r"F:\Unplugged\Hades\e.mp4"),
            clip_at(r"G:\loose.mp4"),
        ];
        let exists = |p: &Path| !p.starts_with(r"F:\");
        assert_eq!(
            clip_folder_parents(&clips, exists),
            [PathBuf::from(r"D:\Clips"), PathBuf::from(r"E:\Old clips")]
        );
        assert!(clip_folder_parents(&[], exists).is_empty());
    }

    #[test]
    fn recording_off_messages_are_shown_as_they_are() {
        for message in [
            "Finish setup first",
            "Recording is off: No working video encoder",
            "Recording has stopped — nothing new to save: video capture keeps failing",
        ] {
            assert_eq!(
                save_failure_message(&SaveFailure::NotSaved(AppError::RecordingOff(
                    message.into()
                ))),
                message
            );
        }
        let no_folder = save_failure_message(&SaveFailure::NotSaved(
            AppError::ClipsDirUnavailable(PathBuf::new()),
        ));
        assert_eq!(no_folder, "Clip not saved: no clips folder is set");
    }

    #[test]
    fn in_game_card_content_follows_the_outcome() {
        let saved: std::result::Result<(), SaveFailure> = Ok(());
        assert_eq!(notice_content(&saved), (NoticeKind::Saved, "Clip saved", None));
        let off: std::result::Result<(), SaveFailure> =
            Err(SaveFailure::NotSaved(AppError::RecordingOff("Recording is off: no encoder".into())));
        assert_eq!(
            notice_content(&off),
            (NoticeKind::Failed, "Clip not saved", Some("Recording is off: no encoder".into()))
        );
        let no_folder: std::result::Result<(), SaveFailure> =
            Err(SaveFailure::NotSaved(AppError::ClipsDirUnavailable(PathBuf::new())));
        assert_eq!(notice_content(&no_folder).2.as_deref(), Some("no clips folder is set"));
        let not_recorded: std::result::Result<(), SaveFailure> = Err(SaveFailure::NotSaved(AppError::NotRecording));
        assert_eq!(
            notice_content(&not_recorded),
            (NoticeKind::Failed, "Clip not saved", Some("This game is not being recorded yet.".into()))
        );
        let not_added: std::result::Result<(), SaveFailure> = Err(SaveFailure::NotAdded {
            path: PathBuf::from(r"E:\Clips\Ember Run\Ember Run 1.mp4"),
            error: AppError::InvalidInput("database is locked".into()),
        });
        let (kind, title, message) = notice_content(&not_added);
        assert_eq!((kind, title), (NoticeKind::Saved, "Clip saved"));
        assert!(message.is_some_and(|m| m.contains("next rescan")));
    }

    #[test]
    fn the_card_uses_the_live_theme_of_the_game_else_its_cache_else_the_default() {
        let cache = tempfile::tempdir().unwrap();
        let mut live = theme::default_theme();
        live.game_id = Some("steam:1".into());
        live.accent = "#ff0000".into();
        assert_eq!(notice_theme("steam:1", Some(live.clone()), cache.path()), live);
        // The live theme of another game (or the default) is not used.
        assert_eq!(notice_theme("steam:2", Some(live), cache.path()), theme::default_theme());
        assert_eq!(notice_theme("steam:2", None, cache.path()), theme::default_theme());
    }

    #[test]
    fn save_sounds_are_distinct_and_follow_the_setting() {
        let saved: std::result::Result<(), SaveFailure> = Ok(());
        let failed: std::result::Result<(), SaveFailure> =
            Err(SaveFailure::NotSaved(AppError::NotRecording));
        let not_added: std::result::Result<(), SaveFailure> = Err(SaveFailure::NotAdded {
            path: PathBuf::from(r"E:\Clips\Hades\Hades 1.mp4"),
            error: AppError::InvalidInput("database is locked".into()),
        });
        // Our own sounds, not Windows sound events.
        assert_eq!(save_sound(true, &saved), Some(chime::SAVED_WAV));
        assert_eq!(save_sound(true, &failed), Some(chime::FAILED_WAV));
        assert_ne!(chime::SAVED_WAV, chime::FAILED_WAV);
        // The file exists: the footage is safe.
        assert_eq!(save_sound(true, &not_added), Some(chime::SAVED_WAV));
        assert_eq!(save_sound(false, &saved), None);
        assert_eq!(save_sound(false, &failed), None);
    }

    #[test]
    fn ffmpeg_licence_is_read_from_the_resource_folder() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join(FFMPEG_LICENSE_RESOURCE);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(&file, "licence text\n").unwrap();
        assert_eq!(ffmpeg_license_text(Some(dir.path())), "licence text\n");
    }

    #[test]
    fn a_missing_licence_file_still_names_the_licence_and_the_source() {
        let dir = tempfile::tempdir().unwrap();
        for text in [ffmpeg_license_text(Some(dir.path())), ffmpeg_license_text(None)] {
            assert!(text.contains("LGPL"), "{text}");
            assert!(text.contains(FFMPEG_SOURCE_URL), "{text}");
            assert!(text.contains("FFMPEG-LICENSE.txt"), "{text}");
        }
    }

    /// Checks the licence text committed in the source tree (`src-tauri/resources`), read
    /// through the same relative path the app uses under its resource folder (target\<profile>
    /// in development, the install folder when installed).
    #[test]
    fn the_committed_licence_in_the_source_tree_is_the_lgpl_v3_text() {
        let text = ffmpeg_license_text(Some(Path::new(env!("CARGO_MANIFEST_DIR"))));
        assert!(
            text.starts_with("                   GNU LESSER GENERAL PUBLIC LICENSE"),
            "{}",
            &text[..text.len().min(200)]
        );
        assert!(text.contains("Version 3, 29 June 2007"));
    }

    /// `tauri.conf.json` bundles the sidecar and the licence at the paths the app reads.
    #[test]
    fn bundle_config_matches_the_paths_the_app_uses() {
        let conf: serde_json::Value =
            serde_json::from_str(include_str!("../tauri.conf.json")).unwrap();
        let bundle = &conf["bundle"];
        assert_eq!(bundle["externalBin"], serde_json::json!(["binaries/ffmpeg"]));
        // Source path -> installed path (under the resource folder).
        assert_eq!(
            bundle["resources"],
            serde_json::json!({
                FFMPEG_LICENSE_RESOURCE: FFMPEG_LICENSE_RESOURCE,
                THIRD_PARTY_NOTICES_RESOURCE: THIRD_PARTY_NOTICES_RESOURCE,
                "../LICENSE": APP_LICENSE_RESOURCE,
            })
        );
        assert_eq!(bundle["targets"], serde_json::json!(["nsis"]));
        assert_eq!(bundle["windows"]["nsis"]["installMode"], "currentUser");
        // Tauri names the sidecar `<externalBin>-<target triple>.exe` in the source tree
        // and installs it as `ffmpeg.exe` beside the app.
        assert_eq!(FFMPEG_DEV, "binaries/ffmpeg-x86_64-pc-windows-msvc.exe");
        assert_eq!(FFMPEG_SIDECAR, "ffmpeg.exe");
    }

    #[test]
    fn the_app_licence_is_mit_with_the_owners_handle() {
        assert!(APP_LICENSE.starts_with("MIT License"));
        assert!(APP_LICENSE.contains("Copyright (c) 2026 Iupin"));
        assert!(APP_LICENSE.contains("Permission is hereby granted, free of charge"));
    }

    #[test]
    fn the_third_party_notices_name_the_noise_suppression_crate_and_its_licence() {
        let notices = fs::read_to_string(
            Path::new(env!("CARGO_MANIFEST_DIR")).join(THIRD_PARTY_NOTICES_RESOURCE),
        )
        .unwrap();
        assert!(notices.contains("nnnoiseless 0.5.2"));
        assert!(notices.contains("BSD-3-Clause"));
        assert!(notices.contains("Copyright (c) 2005-2017, Xiph.Org Foundation"));
        assert!(notices.contains("Permission is hereby granted"));
        // Every crate the noise suppression added to Cargo.lock.
        for name in [
            "rustfft", "realfft", "easyfft", "generic_singleton", "strength_reduce", "transpose",
            "array-init", "primal-check", "num-complex", "anymap3",
        ] {
            assert!(notices.contains(&format!("  {name} ")), "{name} is missing from the notices");
        }
    }

    #[test]
    fn the_dev_sidecar_is_the_pinned_ffmpeg() {
        assert_eq!(
            ffmpeg_version(&ffmpeg_path()).as_deref(),
            Some(FFMPEG_PINNED_VERSION)
        );
    }

    #[test]
    fn parses_ffmpeg_version_line() {
        let out = "ffmpeg version n9.1-7-gb19b76de55-20261130 Copyright (c) 2000-2026 the FFmpeg developers\nbuilt with gcc";
        assert_eq!(
            parse_ffmpeg_version(out).as_deref(),
            Some("n9.1-7-gb19b76de55-20261130")
        );
        assert_eq!(parse_ffmpeg_version("garbage"), None);
        assert_eq!(parse_ffmpeg_version(""), None);
    }

    #[test]
    fn a_rescan_probe_reads_duration_and_overworld_tracks() {
        let stderr = "  Duration: 00:00:30.00, start: 0.000000, bitrate: 20456 kb/s\r\n\
                      \x20 Stream #0:1[0x2](und): Audio: aac (default)\r\n    Metadata:\r\n      handler_name    : Mix\r\n\
                      \x20 Stream #0:2[0x3](und): Audio: aac\r\n    Metadata:\r\n      handler_name    : Game\r\n";
        assert_eq!(
            probe_from_stderr(stderr),
            FileProbe {
                duration_ms: Some(30_000),
                track_titles: vec!["Game".into()],
            }
        );
        assert_eq!(probe_from_stderr("garbage"), FileProbe::default());
    }

    #[test]
    fn a_rescan_probe_of_a_missing_ffmpeg_or_file_reads_nothing() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(
            probe_clip_file(&dir.path().join("no-ffmpeg.exe"), &dir.path().join("a.mp4")),
            FileProbe::default()
        );
        assert_eq!(
            probe_clip_file(&ffmpeg_path(), &dir.path().join("missing.mp4")),
            FileProbe::default()
        );
    }

    #[test]
    fn clip_edits_are_refused_during_a_move_and_wait_for_a_rescan() {
        let gate = Mutex::new(());
        let moving = AtomicBool::new(false);
        assert!(no_scans_or_moves(&gate, &moving).is_ok());
        // A move holds the gate and is marked as moving: refused at once.
        let held = lock(&gate);
        moving.store(true, Ordering::SeqCst);
        match no_scans_or_moves(&gate, &moving) {
            Err(AppError::InvalidInput(m)) => assert!(m.contains("being moved"), "{m}"),
            other => panic!("edit allowed during a move: {:?}", other.map(|_| ())),
        }
        drop(held);
        // A rescan holds the gate briefly: the edit waits for it.
        moving.store(false, Ordering::SeqCst);
        let (locked, is_locked) = std::sync::mpsc::channel();
        std::thread::scope(|scope| {
            scope.spawn(|| {
                let _held = lock(&gate);
                let _ = locked.send(());
                std::thread::sleep(std::time::Duration::from_millis(100));
            });
            is_locked.recv().unwrap();
            assert!(no_scans_or_moves(&gate, &moving).is_ok());
        });
    }

    #[test]
    fn parses_duration() {
        let stderr = "Input #0, mov,mp4\r\n  Duration: 00:01:10.25, start: 0.000000, bitrate: 20456 kb/s\r\n";
        assert_eq!(parse_duration_ms(stderr), Some(70_250));
        assert_eq!(parse_duration_ms("  Duration: N/A, bitrate: N/A"), None);
        assert_eq!(parse_duration_ms("nothing"), None);
    }
}
