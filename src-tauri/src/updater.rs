//! Update checks through Tauri's updater plugin.
//!
//! Where updates come from is set in one place: `plugins.updater.endpoints` in
//! `tauri.conf.json` (empty until the project has a release repository; then
//! `https://github.com/<OWNER>/<REPO>/releases/latest/download/latest.json`). The public key
//! that verifies update signatures is `plugins.updater.pubkey` there. While no endpoint is
//! set, no check runs and nothing is reported as an error.

//!
//! The check runs once, in the background, shortly after start-up; it asks before
//! installing, and neither checks nor installs while a game is being recorded.

use std::time::Duration;

use tauri::{AppHandle, Manager};
use tauri_plugin_dialog::{DialogExt, MessageDialogButtons, MessageDialogKind};
use tauri_plugin_updater::UpdaterExt;

use crate::app;
use crate::applog;
use crate::types::RecorderStatus;

/// How long after start-up the check waits, so it never competes with start-up work.
const STARTUP_DELAY: Duration = Duration::from_secs(15);

/// Whether an update check may run now: only with an endpoint, and never while a game is
/// being recorded (`Buffering` or `Paused`), so an update never costs a recording.
pub fn should_check_updates(status: &RecorderStatus, endpoint: Option<&str>) -> bool {
    let has_endpoint = endpoint.is_some_and(|e| !e.trim().is_empty());
    let recording = matches!(
        status,
        RecorderStatus::Buffering { .. } | RecorderStatus::Paused { .. }
    );
    has_endpoint && !recording
}

/// The first of `plugins.updater.endpoints` (`updater_config` is `plugins.updater`), if any.
pub fn configured_endpoint(updater_config: Option<&serde_json::Value>) -> Option<String> {
    updater_config?
        .get("endpoints")?
        .as_array()?
        .first()?
        .as_str()
        .filter(|e| !e.trim().is_empty())
        .map(str::to_string)
}

/// Starts the start-up update check on the async runtime. Without an endpoint it does
/// nothing (one informational log line).
pub fn check_in_background(app: &AppHandle) {
    let endpoint = configured_endpoint(app.config().plugins.0.get("updater"));
    let Some(endpoint) = endpoint else {
        applog::info("update checks off: no update endpoint is configured");
        return;
    };
    let handle = app.clone();
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(STARTUP_DELAY).await;
        if let Err(e) = check_and_offer(&handle, &endpoint).await {
            applog::warn(&format!("update check failed: {e}"));
        }
    });
}

/// The recorder status now (`Idle` if the app state is not there yet).
fn current_status(app: &AppHandle) -> RecorderStatus {
    app::state(app).map_or(RecorderStatus::Idle, |s| s.engine.status())
}

/// Checks for an update and, if there is one, asks the user; installs (and restarts) only
/// if they agree and no game is being recorded by then.
async fn check_and_offer(app: &AppHandle, endpoint: &str) -> Result<(), String> {
    if !should_check_updates(&current_status(app), Some(endpoint)) {
        applog::info("update check skipped: a game is being recorded");
        return Ok(());
    }
    let exit_handle = app.clone();
    let updater = app
        .updater_builder()
        // The installer closes the app: stop the watcher and any recording first.
        .on_before_exit(move || {
            if let Ok(state) = app::state(&exit_handle) {
                state.engine.shutdown();
            }
        })
        .build()
        .map_err(|e| e.to_string())?;
    let Some(update) = updater.check().await.map_err(|e| e.to_string())? else {
        applog::info("no update available");
        return Ok(());
    };
    applog::info(&format!("update {} available", update.version));
    if !ask_to_install(app, &update.version).await {
        applog::info("update postponed by the user");
        return Ok(());
    }
    // A game may have started while the question was open.
    if !should_check_updates(&current_status(app), Some(endpoint)) {
        applog::info("update postponed: a game is being recorded");
        return Ok(());
    }
    applog::info(&format!("installing update {}", update.version));
    update
        .download_and_install(|_, _| {}, || {})
        .await
        .map_err(|e| e.to_string())?;
    app.restart();
}

/// Asks whether to install `version` now; false if the dialog cannot be shown.
async fn ask_to_install(app: &AppHandle, version: &str) -> bool {
    let (tx, rx) = tokio::sync::oneshot::channel();
    let mut dialog = app
        .dialog()
        .message(format!(
            "Overworld {version} is available. Install it now? Overworld will restart."
        ))
        .title("Update available")
        .kind(MessageDialogKind::Info)
        .buttons(MessageDialogButtons::OkCancelCustom(
            "Install".into(),
            "Later".into(),
        ));
    if let Some(window) = app.get_webview_window("main") {
        dialog = dialog.parent(&window);
    }
    dialog.show(move |install| {
        let _ = tx.send(install);
    });
    rx.await.unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::{Game, GameSource, VideoEncoder};
    use std::path::PathBuf;

    const ENDPOINT: &str = "https://github.com/owner/repo/releases/latest/download/latest.json";

    fn game() -> Game {
        Game {
            id: "steam:1145360".into(),
            name: "Hades".into(),
            install_dir: PathBuf::from(r"C:\Games\Hades"),
            source: GameSource::Steam,
            steam_app_id: Some(1145360),
        }
    }

    #[test]
    fn updater_skips_while_recording() {
        let buffering = RecorderStatus::Buffering {
            game: game(),
            encoder: VideoEncoder::Nvenc,
            audio: true,
            mic_live: false,
            missing_audio: vec![],
        };
        let paused = RecorderStatus::Paused { game: game() };
        assert!(!should_check_updates(&buffering, Some(ENDPOINT)));
        assert!(!should_check_updates(&paused, Some(ENDPOINT)));
        assert!(!should_check_updates(&RecorderStatus::Idle, None));
        assert!(should_check_updates(&RecorderStatus::Idle, Some(ENDPOINT)));
    }

    #[test]
    fn an_empty_endpoint_counts_as_unset() {
        assert!(!should_check_updates(&RecorderStatus::Idle, Some("")));
        assert!(!should_check_updates(&RecorderStatus::Idle, Some("  ")));
    }

    #[test]
    fn a_failed_recorder_does_not_block_updates() {
        let failed = RecorderStatus::Failed {
            message: "No working video encoder".into(),
        };
        // An update may well be what fixes it.
        assert!(should_check_updates(&failed, Some(ENDPOINT)));
    }

    #[test]
    fn endpoint_is_the_first_configured_one() {
        let set = serde_json::json!({ "pubkey": "k", "endpoints": [ENDPOINT, "https://b"] });
        assert_eq!(configured_endpoint(Some(&set)).as_deref(), Some(ENDPOINT));
        let empty = serde_json::json!({ "pubkey": "k", "endpoints": [] });
        assert_eq!(configured_endpoint(Some(&empty)), None);
        let missing = serde_json::json!({ "pubkey": "k" });
        assert_eq!(configured_endpoint(Some(&missing)), None);
        assert_eq!(configured_endpoint(None), None);
    }

    /// The shipped configuration: a public key, no endpoint yet (checks skipped), NSIS
    /// installs passively, and signed updater artifacts are built.
    #[test]
    fn shipped_config_has_a_key_and_no_endpoint_yet() {
        let conf: serde_json::Value =
            serde_json::from_str(include_str!("../tauri.conf.json")).unwrap();
        let updater = &conf["plugins"]["updater"];
        assert!(updater["pubkey"].as_str().is_some_and(|k| k.len() > 40));
        assert_eq!(configured_endpoint(Some(updater)), None);
        // A replayed manifest cannot pair a new version number with an old signed installer.
        assert_eq!(updater["requireSignedVersion"], true);
        assert_eq!(updater["windows"]["installMode"], "passive");
        assert_eq!(conf["bundle"]["createUpdaterArtifacts"], true);
    }
}
