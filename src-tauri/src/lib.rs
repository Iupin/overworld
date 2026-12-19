//! Overworld: a Windows game clipping tool.

pub mod app;
pub mod applog;
pub mod audio;
pub mod batch_delete;
pub mod chime;
pub mod clips_move;
pub mod commands;
pub mod desktop;
pub mod detect;
pub mod editor;
pub mod encoder;
pub mod engine;
pub mod error;
pub mod ffmpeg;
pub mod hotkey;
pub mod library;
pub mod loudness;
pub mod medal_import;
pub mod mic_session;
pub mod mouse_hotkey;
pub mod notice;
pub mod platform;
pub mod recorder;
pub mod recycle_bin;
pub mod screenshot;
pub mod settings;
pub mod theme;
pub mod trim;
pub mod types;
pub mod updater;

use tauri_plugin_global_shortcut::ShortcutState;

/// Builds and runs the Tauri application.
pub fn run() {
    if let Some(dir) = app::data_dir_override(std::env::var_os(app::DATA_DIR_ENV)) {
        // The WebView2 profile follows the overridden data folder too. Set before any
        // thread or webview exists.
        if std::env::var_os("WEBVIEW2_USER_DATA_FOLDER").is_none() {
            std::env::set_var("WEBVIEW2_USER_DATA_FOLDER", dir.join("EBWebView"));
        }
    }
    let built = tauri::Builder::default()
        // First, so a second launch hands over to the running instance before anything else.
        .plugin(tauri_plugin_single_instance::init(app::on_second_instance))
        .plugin(tauri_plugin_autostart::init(
            tauri_plugin_autostart::MacosLauncher::LaunchAgent,
            Some(vec![app::MINIMIZED_ARG]),
        ))
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_shell::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(
            tauri_plugin_global_shortcut::Builder::new()
                .with_handler(|app, shortcut, event| {
                    if event.state == ShortcutState::Pressed {
                        hotkey::key_pressed(app, shortcut);
                    }
                })
                .build(),
        )
        .manage(medal_import::flow::ImportJob::default())
        .on_window_event(app::on_window_event)
        .on_page_load(app::on_page_load)
        .setup(app::setup)
        .invoke_handler(tauri::generate_handler![
            commands::get_settings,
            commands::complete_setup,
            commands::list_microphones,
            commands::list_audio_apps,
            commands::update_settings,
            commands::suspend_hotkey,
            commands::resume_hotkey,
            commands::hotkey_status,
            commands::ignore_current_game,
            commands::move_clips_dir,
            commands::pick_folder,
            commands::list_monitors,
            commands::get_status,
            commands::get_theme,
            commands::save_clip_now,
            commands::list_clips,
            commands::list_games,
            commands::set_game_order,
            commands::list_tags,
            commands::rename_clip,
            commands::set_clip_tags,
            commands::set_clip_mix,
            commands::normalise_clip,
            commands::normalise_queue,
            commands::set_open_clip,
            commands::trim_clip,
            commands::delete_clip,
            commands::delete_clips,
            commands::delete_game_clips,
            commands::list_screenshots,
            commands::rename_screenshot,
            commands::set_screenshot_favourite,
            commands::delete_screenshots,
            commands::copy_screenshot,
            commands::set_clip_favourite,
            commands::reveal_clip,
            commands::reveal_screenshot,
            commands::editor_open,
            commands::editor_save_draft,
            commands::editor_discard_draft,
            commands::editor_has_draft,
            commands::editor_export,
            commands::editor_cancel_export,
            commands::editor_close,
            commands::rescan_library,
            commands::medal_detect,
            commands::medal_import_preview,
            commands::medal_import_start,
            commands::medal_import_cancel,
            commands::get_about,
            commands::start_mic_test,
            commands::stop_mic_test,
            commands::preview_mic_threshold,
            commands::update_state,
            commands::update_check,
            commands::update_install,
            commands::update_later,
            commands::whats_new_startup,
            commands::whats_new_seen,
            commands::whats_new_current,
            commands::ffmpeg_state,
            commands::ffmpeg_download,
            commands::ffmpeg_cancel,
            commands::ffmpeg_offer,
            commands::ffmpeg_pick_custom,
            commands::ffmpeg_use_managed,
        ])
        .build(tauri::generate_context!());
    match built {
        Ok(app) => app.run(app::on_run_event),
        Err(e) => {
            crate::applog::error(&format!("Overworld could not start: {e}"));
            std::process::exit(1);
        }
    }
}
