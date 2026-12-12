//! Tauri commands: the frozen UI contract. `#[tauri::command]` functions only; no logic.
//! Each command delegates to its module once implemented. Argument names are part of the
//! contract (the UI sends them camelCase, see `src/api.ts`).

use std::path::PathBuf;

use crate::error::{AppError, Result};
use crate::types::{
    About, AudioApp, AudioDevice, Clip, GameCount, RecorderStatus, Settings, Theme,
};

#[tauri::command]
pub fn get_settings() -> Result<Settings> {
    Err(AppError::NotImplemented)
}

#[tauri::command]
pub fn complete_setup(
    clips_dir: PathBuf,
    hotkey: String,
    clip_seconds: u32,
    microphone: Option<String>,
) -> Result<Settings> {
    let _ = (clips_dir, hotkey, clip_seconds, microphone);
    Err(AppError::NotImplemented)
}

#[tauri::command]
pub fn list_microphones() -> Result<Vec<AudioDevice>> {
    Err(AppError::NotImplemented)
}

#[tauri::command]
pub fn list_audio_apps() -> Result<Vec<AudioApp>> {
    Err(AppError::NotImplemented)
}

#[tauri::command]
pub fn update_settings(settings: Settings) -> Result<Settings> {
    let _ = settings;
    Err(AppError::NotImplemented)
}

#[tauri::command]
pub fn move_clips_dir(new_dir: PathBuf, move_files: bool) -> Result<Settings> {
    let _ = (new_dir, move_files);
    Err(AppError::NotImplemented)
}

#[tauri::command]
pub fn pick_folder() -> Result<Option<PathBuf>> {
    Err(AppError::NotImplemented)
}

#[tauri::command]
pub fn get_status() -> Result<RecorderStatus> {
    Err(AppError::NotImplemented)
}

#[tauri::command]
pub fn get_theme(game_id: Option<String>) -> Result<Theme> {
    let _ = game_id;
    Err(AppError::NotImplemented)
}

#[tauri::command]
pub fn save_clip_now() -> Result<Clip> {
    Err(AppError::NotImplemented)
}

#[tauri::command]
pub fn list_clips() -> Result<Vec<Clip>> {
    Err(AppError::NotImplemented)
}

#[tauri::command]
pub fn list_games() -> Result<Vec<GameCount>> {
    Err(AppError::NotImplemented)
}

#[tauri::command]
pub fn list_tags() -> Result<Vec<String>> {
    Err(AppError::NotImplemented)
}

#[tauri::command]
pub fn rename_clip(id: i64, name: String) -> Result<Clip> {
    let _ = (id, name);
    Err(AppError::NotImplemented)
}

#[tauri::command]
pub fn set_clip_tags(id: i64, tags: Vec<String>) -> Result<Clip> {
    let _ = (id, tags);
    Err(AppError::NotImplemented)
}

/// `tracks`: the 1-based indices of the clip's source tracks to include in the mix.
#[tauri::command]
pub fn set_clip_mix(id: i64, tracks: Vec<u32>) -> Result<Clip> {
    let _ = (id, tracks);
    Err(AppError::NotImplemented)
}

#[tauri::command]
pub fn delete_clip(id: i64) -> Result<()> {
    let _ = id;
    Err(AppError::NotImplemented)
}

#[tauri::command]
pub fn reveal_clip(id: i64) -> Result<()> {
    let _ = id;
    Err(AppError::NotImplemented)
}

#[tauri::command]
pub fn rescan_library() -> Result<Vec<Clip>> {
    Err(AppError::NotImplemented)
}

#[tauri::command]
pub fn get_about() -> Result<About> {
    Err(AppError::NotImplemented)
}
