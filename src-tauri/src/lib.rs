//! Overworld: a Windows game clipping tool.

pub mod app;
pub mod audio;
pub mod commands;
pub mod detect;
pub mod encoder;
pub mod error;
pub mod hotkey;
pub mod library;
pub mod platform;
pub mod recorder;
pub mod settings;
pub mod theme;
pub mod types;

/// Builds and runs the Tauri application.
///
/// Plugins that need no configuration are registered here; autostart, single-instance
/// and updater are wired in `app.rs` by later tasks.
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_shell::init())
        .plugin(tauri_plugin_global_shortcut::Builder::new().build())
        .invoke_handler(tauri::generate_handler![
            commands::get_settings,
            commands::complete_setup,
            commands::list_microphones,
            commands::list_audio_apps,
            commands::update_settings,
            commands::move_clips_dir,
            commands::pick_folder,
            commands::get_status,
            commands::get_theme,
            commands::save_clip_now,
            commands::list_clips,
            commands::list_games,
            commands::list_tags,
            commands::rename_clip,
            commands::set_clip_tags,
            commands::set_clip_mix,
            commands::delete_clip,
            commands::reveal_clip,
            commands::rescan_library,
            commands::get_about,
        ])
        .run(tauri::generate_context!())
        .expect("error while running the Overworld application");
}
