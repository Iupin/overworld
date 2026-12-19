//! Tauri commands: the frozen UI contract. `#[tauri::command]` functions only; no logic.
//! Each command delegates to `app` or a module. Argument names are part of the contract
//! (the UI sends them camelCase, see `src/api.ts`); the `AppHandle` argument is supplied by
//! Tauri and invisible to the UI.
//!
//! Every command is `async`, so none runs on the main thread; anything that can block runs
//! on a blocking thread through [`app::blocking`].

use std::path::PathBuf;

use tauri::AppHandle;

use crate::ffmpeg;
use crate::app::{self, blocking};
use crate::audio;
use crate::editor::media::EditorMedia;
use crate::editor::model::EditProject;
use crate::error::Result;
use crate::hotkey;
use crate::updater::{self, machine::UpdateState, whats_new::Notes};
use crate::desktop;
use crate::types::{
    About, AudioApp, AudioDevice, Clip, ClipDeleteOutcome, GameCount, GameDeleteResult, ImportPreview, ImportSummary, Monitor,
    RecorderStatus, Screenshot, ScreenshotDeleteOutcome, Settings, Theme,
};

#[tauri::command]
pub async fn get_settings(app: AppHandle) -> Result<Settings> {
    Ok(app::state(&app)?.settings())
}

#[tauri::command]
pub async fn complete_setup(
    app: AppHandle,
    clips_dir: PathBuf,
    hotkey: String,
    clip_seconds: u32,
    microphone: Option<String>,
) -> Result<Settings> {
    blocking(move || app::complete_setup(&app, clips_dir, hotkey, clip_seconds, microphone)).await
}

#[tauri::command]
pub async fn list_microphones() -> Result<Vec<AudioDevice>> {
    blocking(audio::list_microphones).await
}

/// Applications with audio sessions, leaving out Overworld and the current game.
#[tauri::command]
pub async fn list_audio_apps(app: AppHandle) -> Result<Vec<AudioApp>> {
    let game_pid = app::state(&app)?.engine.current_target_pid();
    blocking(move || Ok(audio::list_audio_apps(game_pid))).await
}

#[tauri::command]
pub async fn update_settings(app: AppHandle, settings: Settings) -> Result<Settings> {
    blocking(move || app::update_settings(&app, settings)).await
}

/// Shows a screenshot (by its path, from the `screenshot-saved` event) selected in Explorer.
/// Only screenshots in the clips folder.
#[tauri::command]
pub async fn reveal_screenshot(app: AppHandle, path: PathBuf) -> Result<()> {
    blocking(move || crate::screenshot::flow::reveal(&app, &path)).await
}

/// Unregisters the hotkeys while the UI records a new one (see `hotkey::suspend`).
#[tauri::command]
pub async fn suspend_hotkey(app: AppHandle) -> Result<()> {
    // The epoch at the time of asking: a resume that overtakes this on the blocking pool
    // makes it stale, and it is then ignored.
    let since = hotkey::epoch(&app);
    blocking(move || hotkey::suspend_since(&app, since)).await
}

/// Registers the suspended save hotkey again; `HotkeyTaken` if another program took it.
#[tauri::command]
pub async fn resume_hotkey(app: AppHandle) -> Result<()> {
    blocking(move || hotkey::resume(&app)).await
}

/// Whether the save hotkey works: a mouse hotkey Windows would not let Overworld watch is saved
/// but does not work, and this says why. Changes are also sent as `hotkey-status` events.
#[tauri::command]
pub async fn hotkey_status(app: AppHandle) -> Result<hotkey::HotkeyStatus> {
    blocking(move || Ok(hotkey::status(&app))).await
}

/// Adds the current game's program to the ignored executables; returns the new settings.
#[tauri::command]
pub async fn ignore_current_game(app: AppHandle) -> Result<Settings> {
    blocking(move || app::ignore_current_game(&app)).await
}

#[tauri::command]
pub async fn move_clips_dir(
    app: AppHandle,
    new_dir: PathBuf,
    move_files: bool,
) -> Result<Settings> {
    blocking(move || app::move_clips_dir(&app, new_dir, move_files)).await
}

#[tauri::command]
pub async fn pick_folder(app: AppHandle) -> Result<Option<PathBuf>> {
    app::pick_folder(&app).await
}

/// The screens desktop capture can record, for the screen picker.
#[tauri::command]
pub async fn list_monitors() -> Result<Vec<Monitor>> {
    blocking(|| Ok(desktop::list_monitors())).await
}

#[tauri::command]
pub async fn get_status(app: AppHandle) -> Result<RecorderStatus> {
    app::status(&app)
}

#[tauri::command]
pub async fn get_theme(app: AppHandle, game_id: Option<String>) -> Result<Theme> {
    app::theme(&app, game_id).await
}

#[tauri::command]
pub async fn save_clip_now(app: AppHandle) -> Result<Clip> {
    blocking(move || app::save_clip_exclusive(&app)).await
}

#[tauri::command]
pub async fn list_clips(app: AppHandle) -> Result<Vec<Clip>> {
    blocking(move || app::state(&app)?.library.list_clips()).await
}

#[tauri::command]
pub async fn list_games(app: AppHandle) -> Result<Vec<GameCount>> {
    blocking(move || app::state(&app)?.library.list_games()).await
}

/// Stores the order of the games in the sidebar: `ids` are the games shown, top to bottom.
#[tauri::command]
pub async fn set_game_order(app: AppHandle, ids: Vec<String>) -> Result<()> {
    blocking(move || app::set_game_order(&app, &ids)).await
}

#[tauri::command]
pub async fn list_tags(app: AppHandle) -> Result<Vec<String>> {
    blocking(move || app::state(&app)?.library.list_tags()).await
}

#[tauri::command]
pub async fn rename_clip(app: AppHandle, id: i64, name: String) -> Result<Clip> {
    blocking(move || app::rename_clip(&app, id, &name)).await
}

#[tauri::command]
pub async fn set_clip_tags(app: AppHandle, id: i64, tags: Vec<String>) -> Result<Clip> {
    blocking(move || app::change_library(&app, |library| library.set_tags(id, &tags))).await
}

/// `tracks`: the 1-based indices of the clip's source tracks to include in the mix.
#[tauri::command]
pub async fn set_clip_mix(app: AppHandle, id: i64, tracks: Vec<u32>) -> Result<Clip> {
    blocking(move || app::set_clip_mix(&app, id, &tracks)).await
}

/// The "Normalise" action: queues the clip's loudness normalisation (it runs in the
/// background; `clip-loudness` events tell how it goes). `released`: the player that has the
/// clip open let go of its file for this.
#[tauri::command]
pub async fn normalise_clip(app: AppHandle, id: i64, released: bool) -> Result<()> {
    blocking(move || app::normalise_clip(&app, id, released)).await
}

/// Clips queued for loudness normalisation or being normalised (when the window opens).
#[tauri::command]
pub fn normalise_queue(app: AppHandle) -> Vec<i64> {
    crate::loudness::host::queue(&app).map(|q| q.pending()).unwrap_or_default()
}

/// The clip open in the player or the Editor (`None`: none): it is not normalised meanwhile.
#[tauri::command]
pub fn set_open_clip(app: AppHandle, id: Option<i64>) {
    if let Some(q) = crate::loudness::host::queue(&app) {
        q.set_open(id);
    }
}

/// Quick trim: cuts the clip to `start_ms..end_ms` without re-encoding (the start moves back
/// to the key frame at or before it, at most a second); returns the clip as it is now.
#[tauri::command]
pub async fn trim_clip(app: AppHandle, clip_id: i64, start_ms: i64, end_ms: i64) -> Result<Clip> {
    blocking(move || app::trim_clip(&app, clip_id, start_ms, end_ms)).await
}

#[tauri::command]
pub async fn delete_clip(app: AppHandle, id: i64) -> Result<()> {
    blocking(move || app::delete_clip(&app, id)).await
}

/// Deletes several clips (files to the Recycle Bin); one outcome per clip, in order.
#[tauri::command]
pub async fn delete_clips(app: AppHandle, ids: Vec<i64>) -> Result<Vec<ClipDeleteOutcome>> {
    blocking(move || app::delete_clips(&app, &ids)).await
}

/// A game's "Delete all": deletes the clips `ids` and the screenshots `screenshotIds` the
/// confirmation counted that are still of game `game_id`, keeping every favourite of either
/// kind (decided here, not by the caller). `screenshotIds` may be left out (no screenshot is
/// deleted, and the result is the clips' outcomes as a plain list, as before); with it, the
/// result is `{ clips, screenshots }` (see `GameDeleteResult`).
#[tauri::command]
pub async fn delete_game_clips(
    app: AppHandle,
    game_id: String,
    ids: Vec<i64>,
    screenshot_ids: Option<Vec<i64>>,
) -> Result<GameDeleteResult> {
    blocking(move || app::delete_game_clips(&app, &game_id, &ids, screenshot_ids.as_deref())).await
}

/// Every screenshot in the library, newest first.
#[tauri::command]
pub async fn list_screenshots(app: AppHandle) -> Result<Vec<Screenshot>> {
    blocking(move || app::state(&app)?.library.list_screenshots()).await
}

/// Renames the screenshot's file (as `rename_clip` does a clip's); returns it as it is now.
#[tauri::command]
pub async fn rename_screenshot(app: AppHandle, id: i64, name: String) -> Result<Screenshot> {
    blocking(move || app::rename_screenshot(&app, id, &name)).await
}

/// Makes the screenshot a favourite or no longer one; returns it as it is now.
#[tauri::command]
pub async fn set_screenshot_favourite(app: AppHandle, id: i64, favourite: bool) -> Result<Screenshot> {
    blocking(move || app::set_screenshot_favourite(&app, id, favourite)).await
}

/// Deletes screenshots (files to the Recycle Bin, thumbnails removed); one outcome each, in
/// order.
#[tauri::command]
pub async fn delete_screenshots(app: AppHandle, ids: Vec<i64>) -> Result<Vec<ScreenshotDeleteOutcome>> {
    blocking(move || app::delete_screenshots(&app, &ids)).await
}

/// Puts the screenshot on the clipboard as a picture.
#[tauri::command]
pub async fn copy_screenshot(app: AppHandle, id: i64) -> Result<()> {
    blocking(move || app::copy_screenshot(&app, id)).await
}

/// Makes the clip a favourite or no longer one; returns it as it is now.
#[tauri::command]
pub async fn set_clip_favourite(app: AppHandle, id: i64, favourite: bool) -> Result<Clip> {
    blocking(move || app::set_clip_favourite(&app, id, favourite)).await
}

/// Opens the editor on a clip: its preview media and saved draft (if it still fits).
#[tauri::command]
pub async fn editor_open(app: AppHandle, id: i64) -> Result<EditorMedia> {
    blocking(move || app::editor_open(&app, id)).await
}

#[tauri::command]
pub async fn editor_save_draft(app: AppHandle, project: EditProject) -> Result<()> {
    blocking(move || app::editor_save_draft(&app, &project)).await
}

#[tauri::command]
pub async fn editor_discard_draft(app: AppHandle, clip_id: i64) -> Result<()> {
    blocking(move || app::editor_discard_draft(&app, clip_id)).await
}

/// Whether the clip has an unfinished Editor edit (a quick trim discards it, so the UI asks).
#[tauri::command]
pub async fn editor_has_draft(app: AppHandle, clip_id: i64) -> Result<bool> {
    blocking(move || app::editor_has_draft(&app, clip_id)).await
}

/// Renders and saves the edit; progress arrives as `editor-export-progress` events.
/// `ticket` names this export for `editor_cancel_export` (unique per export).
#[tauri::command]
pub async fn editor_export(
    app: AppHandle,
    project: EditProject,
    name: String,
    replace_original: bool,
    ticket: u64,
) -> Result<Clip> {
    blocking(move || app::editor_export(&app, &project, &name, replace_original, ticket)).await
}

/// Cancels the export with `ticket` (also one that has not started yet); never another.
#[tauri::command]
pub async fn editor_cancel_export(app: AppHandle, ticket: u64) -> Result<()> {
    app::editor_cancel_export(&app, ticket)
}

/// The editor closed: its preview media is removed (the draft stays).
#[tauri::command]
pub async fn editor_close(app: AppHandle, clip_id: i64) -> Result<()> {
    blocking(move || app::editor_close(&app, clip_id)).await
}

#[tauri::command]
pub async fn reveal_clip(app: AppHandle, id: i64) -> Result<()> {
    blocking(move || app::reveal_clip(&app, id)).await
}

#[tauri::command]
pub async fn rescan_library(app: AppHandle) -> Result<Vec<Clip>> {
    blocking(move || app::rescan_library(&app)).await
}

// ---- Import from Medal (src/components/MedalImport.tsx) ----

/// Medal's clips folder from Medal's settings; `null` if Medal is not found.
#[tauri::command]
pub async fn medal_detect() -> Result<Option<PathBuf>> {
    blocking(|| Ok(crate::medal_import::flow::detect())).await
}

/// What importing `folder` would do (counts, sizes, free space, what is skipped).
#[tauri::command]
pub async fn medal_import_preview(app: AppHandle, folder: PathBuf) -> Result<ImportPreview> {
    blocking(move || crate::medal_import::flow::preview(&app, &folder)).await
}

/// Imports `folder`'s new clips; progress as `medal-import-progress`; resolves with the summary.
/// `expect_list`: the preview read Medal's clip list (the import refuses to go on without it).
#[tauri::command]
pub async fn medal_import_start(app: AppHandle, folder: PathBuf, expect_list: bool) -> Result<ImportSummary> {
    blocking(move || crate::medal_import::flow::start(&app, &folder, expect_list)).await
}

/// Stops a running import after nothing of the clip being copied is left.
#[tauri::command]
pub async fn medal_import_cancel(app: AppHandle) -> Result<()> {
    crate::medal_import::flow::cancel(&app);
    Ok(())
}

#[tauri::command]
pub async fn get_about(app: AppHandle) -> Result<About> {
    blocking(move || app::about(&app)).await
}

/// Starts the microphone test with the current settings (stopping one already running);
/// resolves with its id once the microphone and the output are open. Its level arrives as
/// `mic-level`, its end as `mic-test-ended`.
#[tauri::command]
pub async fn start_mic_test(app: AppHandle) -> Result<u64> {
    blocking(move || {
        let state = app::state(&app)?;
        let audio = state.settings().audio;
        state.mic.start(&app, &audio)
    })
    .await
}

/// Tries a gate threshold in the running microphone test while the slider is dragged,
/// without saving it (the slider saves on release). Does nothing if no test runs.
#[tauri::command]
pub fn preview_mic_threshold(app: AppHandle, threshold_db: f32) -> Result<()> {
    app::state(&app)?.mic.preview_threshold(threshold_db);
    Ok(())
}

/// The update button's state (later changes arrive as `update-state`).
#[tauri::command]
pub async fn update_state(app: AppHandle) -> Result<UpdateState> {
    updater::state(&app)
}

/// Checks for an update now (the button was pressed); resolves with the state afterwards.
#[tauri::command]
pub async fn update_check(app: AppHandle) -> Result<UpdateState> {
    updater::check_now(&app).await
}

/// "Update now": downloads, verifies and installs the found update in the background
/// (progress as `update-state`); while the app is busy the install waits.
#[tauri::command]
pub async fn update_install(app: AppHandle) -> Result<()> {
    updater::update_now(&app)
}

/// "Later" while the install waits: it no longer installs by itself; resolves with the state.
#[tauri::command]
pub async fn update_later(app: AppHandle) -> Result<UpdateState> {
    updater::later(&app)
}

/// The notes to show once at this start ("What's new in X"), if any.
#[tauri::command]
pub async fn whats_new_startup(app: AppHandle) -> Result<Option<Notes>> {
    updater::whats_new_at_startup(&app).await
}

/// The "What's new" of `version` was dismissed: it does not show again.
#[tauri::command]
pub async fn whats_new_seen(app: AppHandle, version: String) -> Result<()> {
    blocking(move || updater::whats_new_seen(&app, &version)).await
}

/// The running version's notes, for About.
#[tauri::command]
pub async fn whats_new_current(app: AppHandle) -> Result<Notes> {
    updater::whats_new_current(&app).await
}

// ---- FFmpeg (src/lib/ffmpeg.ts) ----

/// FFmpeg's status (also sent as the `ffmpeg-state` event).
#[tauri::command]
pub async fn ffmpeg_state(app: AppHandle) -> Result<ffmpeg::FfmpegStatus> {
    ffmpeg::status(&app)
}

/// Downloads the standard build (also Retry); progress arrives as events.
#[tauri::command]
pub async fn ffmpeg_download(app: AppHandle) -> Result<ffmpeg::FfmpegStatus> {
    ffmpeg::download(&app)
}

/// Cancels a running download.
#[tauri::command]
pub async fn ffmpeg_cancel(app: AppHandle) -> Result<()> {
    ffmpeg::cancel(&app)
}

/// Whether to show the existing-install dialog (true once; the download then starts).
#[tauri::command]
pub async fn ffmpeg_offer(app: AppHandle) -> Result<bool> {
    ffmpeg::take_offer(&app)
}

/// "Use my own ffmpeg.exe": picks and checks a file; `null` if the dialog was closed.
#[tauri::command]
pub async fn ffmpeg_pick_custom(app: AppHandle) -> Result<Option<ffmpeg::FfmpegStatus>> {
    ffmpeg::pick_custom(&app).await
}

/// "Download the standard build": back to the downloaded one (downloading it if needed).
#[tauri::command]
pub async fn ffmpeg_use_managed(app: AppHandle) -> Result<ffmpeg::FfmpegStatus> {
    ffmpeg::use_managed(&app).await
}

/// Stops the microphone test; does nothing if none runs.
#[tauri::command]
pub async fn stop_mic_test(app: AppHandle) -> Result<()> {
    blocking(move || {
        app::state(&app)?.mic.stop();
        Ok(())
    })
    .await
}
