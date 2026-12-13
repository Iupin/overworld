//! The app shell: shared state and paths, tray, single instance, autostart, window
//! behaviour, and the flows behind the commands (`commands.rs` only calls into here).
//!
//! Threading: everything that can block (disk, ffmpeg, WASAPI, the library, hotkey
//! registration, which waits for the main thread) runs on a blocking thread via
//! [`blocking`] or a thread of its own, never on the main thread. The main thread never
//! waits for those threads, so their waits on it cannot deadlock.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::{Mutex, MutexGuard, OnceLock};

use tauri::menu::{Menu, MenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Emitter, Manager, RunEvent, State, Window, WindowEvent};
use tauri_plugin_autostart::ManagerExt as _;
use tauri_plugin_dialog::DialogExt;
use tauri_plugin_notification::NotificationExt;

use crate::audio;
use crate::encoder;
use crate::error::{AppError, Result};
use crate::hotkey;
use crate::library::{Library, NewClip};
use crate::platform;
use crate::recorder::{self, command::probe_titles_args, Recorder, RecorderDeps, SavedClip};
use crate::settings;
use crate::theme;
use crate::types::{
    events, About, CaptureMode, Clip, ClipSaveFailed, Game, RecorderStatus, Settings, Theme,
    VideoEncoder,
};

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
/// Stand-in for the ffmpeg licence text until the bundling task ships the licence file.
/// TODO(bundling task): replace [`ffmpeg_license_text`]'s body with the bundled file's text.
pub const FFMPEG_LICENSE_PLACEHOLDER: &str = "FFmpeg is licensed under the GNU Lesser General \
     Public License, version 3 (LGPL v3). Overworld runs an unmodified LGPL build of FFmpeg \
     as a separate program. The full licence text is installed with Overworld.";
const NO_GAME_MESSAGE: &str = "No game is being recorded";

/// Where the app keeps its files.
#[derive(Debug, Clone, PartialEq)]
pub struct AppPaths {
    pub settings_file: PathBuf,
    pub db_file: PathBuf,
    pub thumbs_dir: PathBuf,
    pub theme_cache_dir: PathBuf,
    pub buffer_root: PathBuf,
    pub encoder_cache: PathBuf,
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
        }
    }
}

pub struct AppState {
    /// Held only for quick reads and writes. Writers also hold `settings_write`.
    pub settings: Mutex<Settings>,
    pub library: Library,
    /// Set once the encoder is known (see [`init_recorder`]), which can take a while.
    pub recorder: OnceLock<Recorder>,
    pub current_game: Mutex<Option<Game>>,
    pub paths: AppPaths,
    /// Serialises read-modify-write-save of the settings (`settings::save` uses a fixed
    /// temporary file name, and a hotkey change must not interleave with another).
    settings_write: Mutex<()>,
    /// A hotkey or tray save is running; further presses are ignored until it ends.
    saving: AtomicBool,
}

impl AppState {
    pub fn new(settings: Settings, library: Library, paths: AppPaths) -> Self {
        AppState {
            settings: Mutex::new(settings),
            library,
            recorder: OnceLock::new(),
            current_game: Mutex::new(None),
            paths,
            settings_write: Mutex::new(()),
            saving: AtomicBool::new(false),
        }
    }

    /// A copy of the current settings.
    pub fn settings(&self) -> Settings {
        lock(&self.settings).clone()
    }

    pub fn recorder(&self) -> Option<&Recorder> {
        self.recorder.get()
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

/// The Tauri `setup` hook: state, tray, window, hotkey, autostart, then the slow parts
/// (encoder probe, library rescan) on a background thread so the window appears at once.
pub fn setup(app: &mut tauri::App) -> std::result::Result<(), Box<dyn std::error::Error>> {
    let handle = app.handle().clone();
    let data_dir = handle.path().app_local_data_dir()?;
    let paths = AppPaths::under(&data_dir, &std::env::temp_dir());
    for dir in [&data_dir, &paths.thumbs_dir, &paths.theme_cache_dir] {
        // Failures surface later where the folder is needed.
        let _ = fs::create_dir_all(dir);
    }
    let settings = settings::load(&paths.settings_file);
    let library = match Library::open(&paths.db_file) {
        Ok(library) => library,
        Err(e) => {
            eprintln!(
                "cannot open the clip library {}: {e}",
                paths.db_file.display()
            );
            notify(
                &handle,
                "The clip library could not be opened; clips will not be remembered.",
            );
            Library::open_in_memory()?
        }
    };

    allow_asset_dir(&handle, &paths.thumbs_dir);
    allow_asset_dir(&handle, &paths.theme_cache_dir);
    if let Some(dir) = &settings.clips_dir {
        allow_asset_dir(&handle, dir);
    }
    app.manage(hotkey::CurrentHotkey::default());
    let setup_complete = settings.setup_complete;
    let hotkey_text = settings.hotkey.clone();
    let autostart = settings.autostart;
    app.manage(AppState::new(settings, library, paths));

    build_tray(&handle)?;
    if !std::env::args().any(|a| a == MINIMIZED_ARG) {
        show_main_window(&handle);
    }
    if setup_complete {
        // On the main thread, registration runs directly.
        if let Err(e) = hotkey::register(&handle, &hotkey_text) {
            notify(&handle, &format!("The save hotkey is not active: {e}"));
        }
        apply_autostart(&handle, autostart);
    }

    std::thread::Builder::new()
        .name("overworld-startup".into())
        .spawn(move || {
            init_recorder(&handle);
            if setup_complete {
                rescan_in_background(&handle);
            }
        })?;
    Ok(())
}

/// Chooses the encoder (a cached result, else probes that can take up to ~40 s) and
/// creates the recorder. Call on a background thread, once; later calls do nothing.
pub fn init_recorder(app: &AppHandle) {
    let Ok(state) = state(app) else { return };
    if state.recorder().is_some() {
        return;
    }
    let ffmpeg = ffmpeg_path();
    let encoder = encoder::cached_or_select(
        &state.paths.encoder_cache,
        &encoder::gpu_driver_version(),
        |e| encoder::probe_with_ffmpeg(&ffmpeg, e),
    )
    // No probe worked (e.g. ffmpeg is missing): starting will fail and report why.
    .unwrap_or(VideoEncoder::Cpu);
    let modes = platform::modes_for_build(
        platform::windows_build(),
        state.settings().force_legacy_capture,
    );
    let deps = RecorderDeps {
        ffmpeg,
        buffer_root: state.paths.buffer_root.clone(),
        encoder,
        modes,
    };
    let tooltips = tooltip_sender(app);
    let handle = app.clone();
    let recorder = Recorder::new(deps, move |status| {
        let _ = handle.emit(events::STATUS_CHANGED, &status);
        let _ = tooltips.send(tooltip_for(&status));
    });
    let _ = state.recorder.set(recorder);
}

/// Allows the webview's asset protocol to read files under `dir` (clips, thumbnails,
/// artwork). Best effort: a failure only means images or videos do not show.
pub fn allow_asset_dir(app: &AppHandle, dir: &Path) {
    if let Err(e) = app.asset_protocol_scope().allow_directory(dir, true) {
        eprintln!("cannot allow {} for the webview: {e}", dir.display());
    }
}

/// Registers or removes the autostart entry (which starts the app with `--minimized`).
pub fn apply_autostart(app: &AppHandle, enabled: bool) {
    let autolaunch = app.autolaunch();
    let result = if enabled {
        autolaunch.enable()
    } else {
        autolaunch.disable()
    };
    if let Err(e) = result {
        eprintln!("cannot change autostart: {e}");
    }
}

/// The Tauri run-event hook: stops recording when the app exits.
pub fn on_run_event(app: &AppHandle, event: RunEvent) {
    if let RunEvent::Exit = event {
        if let Some(recorder) = state(app).ok().as_ref().and_then(|s| s.recorder()) {
            recorder.stop();
        }
    }
}

/// Closing the main window hides it; the app keeps running in the tray.
pub fn on_window_event(window: &Window, event: &WindowEvent) {
    if let WindowEvent::CloseRequested { api, .. } = event {
        if window.label() == MAIN_WINDOW {
            api.prevent_close();
            let _ = window.hide();
        }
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

/// A channel whose messages become the tray tooltip, applied in order by a thread of its
/// own: setting a tooltip waits for the main thread, and the recorder may publish a status
/// while the main thread waits for it (e.g. stopping at exit).
fn tooltip_sender(app: &AppHandle) -> mpsc::Sender<String> {
    let (tx, rx) = mpsc::channel::<String>();
    let handle = app.clone();
    let _ = std::thread::Builder::new()
        .name("overworld-tray".into())
        .spawn(move || {
            for text in rx {
                if let Some(tray) = handle.tray_by_id(TRAY_ID) {
                    let _ = tray.set_tooltip(Some(text));
                }
            }
        });
    tx
}

fn notify(app: &AppHandle, body: &str) {
    let _ = app
        .notification()
        .builder()
        .title(APP_NAME)
        .body(body)
        .show();
}

fn notify_with_sound(app: &AppHandle, body: &str) {
    let _ = app
        .notification()
        .builder()
        .title(APP_NAME)
        .body(body)
        .sound("Default")
        .show();
}

// ---- saving clips ----

/// What the hotkey and the tray's `Save clip` do: [`save_clip_flow`] on a thread of its
/// own. A press while a save is still running is ignored.
pub fn trigger_save(app: &AppHandle) {
    let Ok(state) = state(app) else { return };
    if state.saving.swap(true, Ordering::SeqCst) {
        return;
    }
    let handle = app.clone();
    let spawned = std::thread::Builder::new()
        .name("overworld-save".into())
        .spawn(move || {
            let _ = save_clip_flow(&handle);
            if let Ok(state) = self::state(&handle) {
                state.saving.store(false, Ordering::SeqCst);
            }
        });
    if spawned.is_err() {
        state.saving.store(false, Ordering::SeqCst);
    }
}

/// Saves the last N seconds and adds the clip to the library, then emits `clip-saved` and
/// `library-changed` and shows a notification with a sound. On failure emits
/// `clip-save-failed` and shows a notification (`No game is being recorded` when idle).
/// Blocks for the length of the save; call off the main thread.
pub fn save_clip_flow(app: &AppHandle) -> Result<Clip> {
    let result = state(app).and_then(|state| save_and_add(&state));
    match &result {
        Ok(clip) => {
            let _ = app.emit(events::CLIP_SAVED, clip);
            let _ = app.emit(events::LIBRARY_CHANGED, ());
            notify_with_sound(app, &format!("Clip saved — {}", clip.game_name));
        }
        Err(e) => {
            let message = save_failure_message(e);
            let _ = app.emit(
                events::CLIP_SAVE_FAILED,
                ClipSaveFailed {
                    message: message.clone(),
                },
            );
            notify(app, &message);
        }
    }
    result
}

fn save_and_add(state: &AppState) -> Result<Clip> {
    let recorder = state.recorder().ok_or(AppError::NotRecording)?;
    let game = recorded_game(&recorder.status())
        .or_else(|| lock(&state.current_game).clone())
        .ok_or(AppError::NotRecording)?;
    let settings = state.settings();
    let saved = recorder.save_clip(&settings, &state.paths.thumbs_dir)?;
    add_saved_clip(&state.library, &game, saved)
}

fn recorded_game(status: &RecorderStatus) -> Option<Game> {
    match status {
        RecorderStatus::Buffering { game, .. } | RecorderStatus::Paused { game } => {
            Some(game.clone())
        }
        _ => None,
    }
}

/// Adds a saved clip to the library. If a rescan already added the same file, that row is
/// returned instead of failing the save.
pub fn add_saved_clip(library: &Library, game: &Game, saved: SavedClip) -> Result<Clip> {
    let path = saved.path.clone();
    let name = saved
        .path
        .file_stem()
        .map_or_else(|| game.name.clone(), |s| s.to_string_lossy().into_owned());
    let added = library.add_clip(NewClip {
        path: saved.path,
        game_id: game.id.clone(),
        game_name: game.name.clone(),
        name,
        created_at: saved.created_at,
        duration_ms: saved.duration_ms,
        size_bytes: saved.size_bytes,
        thumbnail_path: saved.thumbnail,
        tracks: saved.tracks,
    });
    match added {
        Ok(clip) => Ok(clip),
        Err(e) => library
            .list_clips()?
            .into_iter()
            .find(|c| same_path(&c.path, &path))
            .ok_or(e),
    }
}

fn save_failure_message(e: &AppError) -> String {
    match e {
        AppError::NotRecording => NO_GAME_MESSAGE.to_string(),
        AppError::ClipsDirUnavailable(dir) => format!(
            "Clip not saved: the clips folder {} is not available",
            dir.display()
        ),
        other => format!("Clip not saved: {other}"),
    }
}

// ---- settings ----

/// Normalises allowed apps with [`settings::normalize_app`], dropping invalid entries and
/// duplicates (first one wins). More than [`audio::MAX_APPS`] is `InvalidInput`.
pub fn normalize_apps(apps: &[String]) -> Result<Vec<String>> {
    let mut out: Vec<String> = Vec::new();
    for app in apps.iter().filter_map(|a| settings::normalize_app(a)) {
        if !out.contains(&app) {
            out.push(app);
        }
    }
    if out.len() > audio::MAX_APPS {
        return Err(AppError::InvalidInput(format!(
            "at most {} applications can be recorded, got {}",
            audio::MAX_APPS,
            out.len()
        )));
    }
    Ok(out)
}

/// The settings `update_settings` would store: `incoming` with allowed apps normalised,
/// validated, and with the clips folder and setup state kept from `previous` (those change
/// only through `move_clips_dir` and `complete_setup`).
pub fn merged_settings(previous: &Settings, incoming: Settings) -> Result<Settings> {
    let mut next = incoming;
    next.clips_dir = previous.clips_dir.clone();
    next.setup_complete = previous.setup_complete;
    next.audio.allowed_apps = normalize_apps(&next.audio.allowed_apps)?;
    settings::validate(&next)?;
    Ok(next)
}

/// Stores new settings. A hotkey that cannot be registered fails with `HotkeyTaken`,
/// keeping the previous hotkey registered and the previous settings saved. Audio changes go
/// to the recorder (which decides whether to restart); autostart follows the setting.
///
/// Clip length: the recorder reads `clip_seconds` from the settings passed to each save,
/// so a new length applies to the next save. Its buffer keeps the length it was started
/// or last saved with, so a longer length only fills up once a save or a restart happens.
pub fn update_settings(app: &AppHandle, incoming: Settings) -> Result<Settings> {
    let state = state(app)?;
    let _write = lock(&state.settings_write);
    let previous = state.settings();
    let next = merged_settings(&previous, incoming)?;
    commit_settings(app, &state, &previous, next)
}

/// Registers a changed hotkey, saves, publishes and applies `next`; on a failed save the
/// previous hotkey is registered again. The caller holds `settings_write`.
fn commit_settings(
    app: &AppHandle,
    state: &AppState,
    previous: &Settings,
    next: Settings,
) -> Result<Settings> {
    let hotkey_changed = next.setup_complete
        && (!previous.setup_complete
            || hotkey::parse(&previous.hotkey).ok() != hotkey::parse(&next.hotkey).ok());
    if hotkey_changed {
        hotkey::register(app, &next.hotkey)?;
    }
    if let Err(e) = settings::save(&state.paths.settings_file, &next) {
        if hotkey_changed && previous.setup_complete {
            let _ = hotkey::register(app, &previous.hotkey);
        }
        return Err(e);
    }
    *lock(&state.settings) = next.clone();

    if next.audio != previous.audio {
        if let Some(recorder) = state.recorder() {
            recorder.update_audio(next.audio.clone());
        }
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

/// Switches the clips folder to `new_dir` (which must be writable). With `move_files`, the
/// game folders (first-level folders holding `.mp4` files) move there first and the library
/// follows them; otherwise the library is rescanned against the new folder.
pub fn move_clips_dir(app: &AppHandle, new_dir: PathBuf, move_files: bool) -> Result<Settings> {
    if !settings::is_writable_dir(&new_dir) {
        return Err(AppError::ClipsDirUnavailable(new_dir));
    }
    let state = state(app)?;
    let _write = lock(&state.settings_write);
    let previous = state.settings();
    let old_dir = previous.clips_dir.clone();
    if old_dir
        .as_deref()
        .is_some_and(|old| same_path(old, &new_dir))
    {
        return Ok(previous);
    }
    if move_files {
        if let Some(old) = old_dir.as_deref().filter(|old| old.is_dir()) {
            let moved = move_game_folders(&state.library, old, &new_dir);
            let _ = app.emit(events::LIBRARY_CHANGED, ());
            moved?;
        }
    }
    let mut next = previous.clone();
    next.clips_dir = Some(new_dir.clone());
    let saved = commit_settings(app, &state, &previous, next)?;
    let ffmpeg = ffmpeg_path();
    // The folder has switched either way; a failed rescan only delays the library.
    let rescanned = state
        .library
        .rescan(&new_dir, |p| probe_duration_ms(&ffmpeg, p));
    if let Err(e) = &rescanned {
        eprintln!("rescan of {} failed: {e}", new_dir.display());
    }
    if rescanned.unwrap_or(false) || move_files {
        let _ = app.emit(events::LIBRARY_CHANGED, ());
    }
    Ok(saved)
}

/// Moves each game folder of `old_dir` into `new_dir` (merging into a folder of the same
/// name) and repoints the library at it. Nothing moves if a file already exists at a
/// destination, or if one folder lies inside the other. A folder that fails part-way is
/// moved back as far as possible and the error returned; folders moved before it stay
/// moved (and repointed), so the library always matches the files.
pub fn move_game_folders(library: &Library, old_dir: &Path, new_dir: &Path) -> Result<()> {
    if is_within(new_dir, old_dir) || is_within(old_dir, new_dir) {
        return Err(AppError::InvalidInput(format!(
            "{} and {} must not be inside one another",
            old_dir.display(),
            new_dir.display()
        )));
    }
    let folders = game_folders(old_dir)?;
    for folder in &folders {
        if let Some(name) = folder.file_name() {
            if let Some(taken) = first_collision(folder, &new_dir.join(name))? {
                return Err(AppError::InvalidInput(format!(
                    "{} already exists",
                    taken.display()
                )));
            }
        }
    }
    for folder in folders {
        let Some(name) = folder.file_name() else {
            continue;
        };
        let target = new_dir.join(name);
        let mut moved = Vec::new();
        if let Err(e) = move_tree(&folder, &target, &mut moved) {
            for (from, to) in moved.iter().rev() {
                let _ = move_file(to, from);
            }
            return Err(e);
        }
        let _ = fs::remove_dir_all(&folder);
        library.repoint(&folder, &target)?;
    }
    Ok(())
}

/// First-level folders of `dir` that directly contain at least one `.mp4` file.
fn game_folders(dir: &Path) -> Result<Vec<PathBuf>> {
    let mut folders = Vec::new();
    for entry in fs::read_dir(dir)? {
        let path = entry?.path();
        if path.is_dir() && contains_mp4(&path) {
            folders.push(path);
        }
    }
    Ok(folders)
}

fn contains_mp4(dir: &Path) -> bool {
    fs::read_dir(dir).into_iter().flatten().flatten().any(|e| {
        let p = e.path();
        p.is_file() && p.extension().is_some_and(|x| x.eq_ignore_ascii_case("mp4"))
    })
}

/// The first file under `src` whose counterpart under `dst` already exists.
fn first_collision(src: &Path, dst: &Path) -> Result<Option<PathBuf>> {
    if !dst.exists() {
        return Ok(None);
    }
    for entry in fs::read_dir(src)? {
        let path = entry?.path();
        let Some(name) = path.file_name() else {
            continue;
        };
        let counterpart = dst.join(name);
        if path.is_dir() {
            if let Some(hit) = first_collision(&path, &counterpart)? {
                return Ok(Some(hit));
            }
        } else if counterpart.exists() {
            return Ok(Some(counterpart));
        }
    }
    Ok(None)
}

/// Moves every file under `src` to the same place under `dst`, recording each move.
fn move_tree(src: &Path, dst: &Path, moved: &mut Vec<(PathBuf, PathBuf)>) -> Result<()> {
    fs::create_dir_all(dst)?;
    for entry in fs::read_dir(src)? {
        let path = entry?.path();
        let Some(name) = path.file_name() else {
            continue;
        };
        let target = dst.join(name);
        if path.is_dir() {
            move_tree(&path, &target, moved)?;
        } else {
            move_file(&path, &target)?;
            moved.push((path, target));
        }
    }
    Ok(())
}

/// Renames, or copies then deletes when the destination is on another drive. Never
/// overwrites; a partial copy is removed.
fn move_file(from: &Path, to: &Path) -> Result<()> {
    if to.exists() {
        return Err(AppError::InvalidInput(format!(
            "{} already exists",
            to.display()
        )));
    }
    if fs::rename(from, to).is_ok() {
        return Ok(());
    }
    if let Err(e) = fs::copy(from, to) {
        let _ = fs::remove_file(to);
        return Err(e.into());
    }
    fs::remove_file(from).map_err(AppError::from)
}

/// Whether `inner` is `outer` or below it, comparing case-insensitively as Windows does.
fn is_within(inner: &Path, outer: &Path) -> bool {
    let key = |p: &Path| -> Vec<String> {
        p.components()
            .map(|c| c.as_os_str().to_string_lossy().to_lowercase())
            .collect()
    };
    let (inner, outer) = (key(inner), key(outer));
    inner.len() >= outer.len() && inner[..outer.len()] == outer[..]
}

fn same_path(a: &Path, b: &Path) -> bool {
    is_within(a, b) && is_within(b, a)
}

// ---- library ----

/// Runs a library change and emits `library-changed` if it succeeded.
pub fn change_library<T>(app: &AppHandle, f: impl FnOnce(&Library) -> Result<T>) -> Result<T> {
    let state = state(app)?;
    let result = f(&state.library)?;
    let _ = app.emit(events::LIBRARY_CHANGED, ());
    Ok(result)
}

/// Rebuilds the clip's mix track with the bundled ffmpeg, then records the new selection.
pub fn set_clip_mix(app: &AppHandle, id: i64, tracks: &[u32]) -> Result<Clip> {
    let ffmpeg = ffmpeg_path();
    change_library(app, |library| {
        library.set_mix(id, tracks, |clip, labels, mix| {
            recorder::remix_clip(&ffmpeg, clip, labels, mix)
        })
    })
}

/// Reconciles the library with the clips folder; emits `library-changed` if it changed.
/// Without a clips folder there is nothing to scan.
pub fn rescan_library(app: &AppHandle) -> Result<Vec<Clip>> {
    let state = state(app)?;
    if let Some(dir) = state.settings().clips_dir {
        let ffmpeg = ffmpeg_path();
        if state
            .library
            .rescan(&dir, |p| probe_duration_ms(&ffmpeg, p))?
        {
            let _ = app.emit(events::LIBRARY_CHANGED, ());
        }
    }
    state.library.list_clips()
}

fn rescan_in_background(app: &AppHandle) {
    let handle = app.clone();
    let _ = std::thread::Builder::new()
        .name("overworld-rescan".into())
        .spawn(move || {
            if let Err(e) = rescan_library(&handle) {
                eprintln!("library rescan failed: {e}");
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
    Ok(state(app)?
        .recorder()
        .map_or(RecorderStatus::Idle, Recorder::status))
}

/// The current game's theme (fetching artwork if needed), a cached theme for another game,
/// or the default theme.
pub async fn theme(app: &AppHandle, game_id: Option<String>) -> Result<Theme> {
    let Some(game_id) = game_id else {
        return Ok(theme::default_theme());
    };
    let (current, cache_dir) = {
        let state = state(app)?;
        let current = lock(&state.current_game)
            .clone()
            .filter(|g| g.id == game_id);
        (current, state.paths.theme_cache_dir.clone())
    };
    Ok(match current {
        Some(game) => theme::theme_for(&game, &cache_dir).await,
        None => theme::cached(&game_id, &cache_dir).unwrap_or_else(theme::default_theme),
    })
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
        ffmpeg_version: ffmpeg_version(&ffmpeg_path()).unwrap_or_else(|| "unknown".into()),
        ffmpeg_license: ffmpeg_license_text(),
        ffmpeg_source_url: FFMPEG_SOURCE_URL.to_string(),
        legacy_capture: capture == CaptureMode::Monitor,
    })
}

/// The ffmpeg licence text shown in About.
/// TODO(bundling task): return the text of the licence file bundled with the installer.
pub fn ffmpeg_license_text() -> String {
    FFMPEG_LICENSE_PLACEHOLDER.to_string()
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

/// A clip's duration, read from `ffmpeg -i` (used when a rescan finds a new file).
fn probe_duration_ms(ffmpeg: &Path, clip: &Path) -> Option<i64> {
    let output = run_ffmpeg(ffmpeg, &probe_titles_args(clip))?;
    parse_duration_ms(&String::from_utf8_lossy(&output.stderr))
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
mod tests {
    use super::*;
    use crate::types::{AudioSettings, ClipTrack, GameSource};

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
        let clip = add_saved_clip(&library, &game(), saved(&path)).unwrap();
        assert_eq!(clip.id, existing[0].id);
        assert_eq!(library.list_clips().unwrap().len(), 1);
    }

    #[test]
    fn apps_are_normalised_deduplicated_and_capped() {
        let apps: Vec<String> = ["Discord.exe", r"C:\x\discord.EXE", "notes.txt", "obs64.exe"]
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
            save_failure_message(&AppError::NotRecording),
            "No game is being recorded"
        );
        assert!(
            save_failure_message(&AppError::ClipsDirUnavailable(PathBuf::from(r"E:\Clips")))
                .contains(r"E:\Clips")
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
    fn parses_duration() {
        let stderr = "Input #0, mov,mp4\r\n  Duration: 00:01:10.25, start: 0.000000, bitrate: 20456 kb/s\r\n";
        assert_eq!(parse_duration_ms(stderr), Some(70_250));
        assert_eq!(parse_duration_ms("  Duration: N/A, bitrate: N/A"), None);
        assert_eq!(parse_duration_ms("nothing"), None);
    }

    #[test]
    fn game_folders_move_and_the_library_follows() {
        let old = tempfile::tempdir().unwrap();
        let new = tempfile::tempdir().unwrap();
        let clip = clip_file(old.path(), "Hades", "Hades 1.mp4");
        clip_file(old.path(), "东方", "东方 1.mp4");
        fs::create_dir_all(old.path().join("Unrelated")).unwrap();
        fs::write(old.path().join("Unrelated").join("notes.txt"), b"x").unwrap();
        let library = Library::open_in_memory().unwrap();
        library.rescan(old.path(), |_| Some(1000)).unwrap();

        move_game_folders(&library, old.path(), new.path()).unwrap();

        assert!(!clip.exists());
        assert!(new.path().join("Hades").join("Hades 1.mp4").is_file());
        assert!(new.path().join("东方").join("东方 1.mp4").is_file());
        assert!(
            old.path().join("Unrelated").join("notes.txt").is_file(),
            "non-game folder stays"
        );
        let paths: Vec<PathBuf> = library
            .list_clips()
            .unwrap()
            .into_iter()
            .map(|c| c.path)
            .collect();
        assert_eq!(paths.len(), 2);
        assert!(paths.iter().all(|p| p.starts_with(new.path())), "{paths:?}");
    }

    #[test]
    fn move_merges_into_an_existing_game_folder_but_never_overwrites() {
        let old = tempfile::tempdir().unwrap();
        let new = tempfile::tempdir().unwrap();
        clip_file(old.path(), "Hades", "Hades 1.mp4");
        clip_file(new.path(), "Hades", "Hades 2.mp4");
        let library = Library::open_in_memory().unwrap();
        move_game_folders(&library, old.path(), new.path()).unwrap();
        assert!(new.path().join("Hades").join("Hades 1.mp4").is_file());
        assert!(new.path().join("Hades").join("Hades 2.mp4").is_file());

        let old = tempfile::tempdir().unwrap();
        let original = clip_file(old.path(), "Hades", "Hades 2.mp4");
        let err = move_game_folders(&library, old.path(), new.path()).unwrap_err();
        assert!(matches!(err, AppError::InvalidInput(_)), "{err:?}");
        assert!(original.is_file(), "nothing moved on a collision");
    }

    #[test]
    fn move_into_own_subfolder_is_rejected() {
        let old = tempfile::tempdir().unwrap();
        clip_file(old.path(), "Hades", "Hades 1.mp4");
        let library = Library::open_in_memory().unwrap();
        let inner = old.path().join("Sub");
        assert!(matches!(
            move_game_folders(&library, old.path(), &inner),
            Err(AppError::InvalidInput(_))
        ));
    }

    #[test]
    fn path_comparison_ignores_case() {
        assert!(same_path(Path::new(r"C:\Clips"), Path::new(r"c:\clips")));
        assert!(is_within(
            Path::new(r"C:\Clips\Hades"),
            Path::new(r"C:\clips")
        ));
        assert!(!is_within(
            Path::new(r"C:\ClipsOld"),
            Path::new(r"C:\Clips")
        ));
    }
}
