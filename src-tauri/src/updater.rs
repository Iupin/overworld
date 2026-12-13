//! Update checks through Tauri's updater plugin.
//!
//! Where updates come from is set in one place: `plugins.updater.endpoints` in
//! `tauri.conf.json` (empty until the project has a release repository; then
//! `https://github.com/<OWNER>/<REPO>/releases/latest/download/latest.json`). The public key
//! that verifies update signatures is `plugins.updater.pubkey` there. While no endpoint is
//! set, no check runs and nothing is reported as an error.
//!
//! The check runs once, in the background, shortly after start-up. It asks before
//! installing, and never closes the app for an install while a game is being recorded: the
//! recording state is checked before the check, after the user's answer, and again after
//! the download, right before the installer takes over (a download can take a while).

use std::io;
use std::time::Duration;

use tauri::{AppHandle, Manager};
use tauri_plugin_dialog::{DialogExt, MessageDialogButtons, MessageDialogKind};
use tauri_plugin_updater::{Update, Updater, UpdaterExt};

use crate::app;
use crate::applog;
use crate::error::{AppError, Result};
use crate::types::RecorderStatus;

/// How long after start-up the check waits, so it never competes with start-up work.
const STARTUP_DELAY: Duration = Duration::from_secs(15);

/// Whether an update check (or install) may run now: only with an endpoint, and never while
/// a game is being recorded (`Buffering` or `Paused`), so an update never costs a recording.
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

/// How an update run ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// A game was being recorded before the check: nothing was asked.
    Skipped,
    NoUpdate,
    /// The user chose "Later".
    Declined,
    /// A game was being recorded after the answer or after the download: not installed
    /// (the downloaded bytes are dropped; the next start offers the update again).
    Postponed,
    /// The installer was started (on Windows it closes the app).
    Installed,
    /// Starting the installer failed (why). The engine may already have been shut down
    /// for it, so recording is off until Overworld is restarted.
    InstallFailed(String),
}

/// What to tell the user about an update run, if anything: a postponed update (the user
/// chose Install, but a game is being recorded) and a failed install.
pub fn outcome_notice(outcome: &Outcome) -> Option<String> {
    match outcome {
        Outcome::Postponed => Some("Update postponed until you finish playing".into()),
        Outcome::InstallFailed(why) => Some(format!(
            "The update could not be installed ({why}). Please restart Overworld: recording \
             is off until you do."
        )),
        _ => None,
    }
}

/// The steps of an update run: the plugin and the dialog in the app, fakes in tests.
trait UpdateSteps {
    /// The recorder status now.
    fn status(&self) -> RecorderStatus;
    /// The version of an available update, if any.
    async fn check(&mut self) -> Result<Option<String>>;
    /// Whether the user wants `version` installed now.
    async fn ask(&mut self, version: &str) -> bool;
    /// Downloads (and keeps) the update found by `check`.
    async fn download(&mut self) -> Result<Vec<u8>>;
    /// Verifies and runs the installer.
    fn install(&mut self, bytes: Vec<u8>) -> Result<()>;
}

/// Whether no game is being recorded now (see [`should_check_updates`]).
fn no_recording(steps: &impl UpdateSteps, endpoint: &str) -> bool {
    should_check_updates(&steps.status(), Some(endpoint))
}

/// One update run: check, ask, download, then install only if no game is being recorded
/// at each of those points.
async fn run_update(steps: &mut impl UpdateSteps, endpoint: &str) -> Result<Outcome> {
    if !no_recording(&*steps, endpoint) {
        applog::info("update check skipped: a game is being recorded");
        return Ok(Outcome::Skipped);
    }
    let Some(version) = steps.check().await? else {
        applog::info("no update available");
        return Ok(Outcome::NoUpdate);
    };
    applog::info(&format!("update {version} available"));
    if !steps.ask(&version).await {
        applog::info("update postponed by the user");
        return Ok(Outcome::Declined);
    }
    // A game may have started while the question was open.
    if !no_recording(&*steps, endpoint) {
        applog::info("update postponed: a game is being recorded");
        return Ok(Outcome::Postponed);
    }
    let bytes = steps.download().await?;
    // And during the download, which can take a while: the installer would close the app.
    if !no_recording(&*steps, endpoint) {
        applog::info("update postponed: a game is being recorded");
        // The bytes are dropped; the next start offers the update again.
        return Ok(Outcome::Postponed);
    }
    applog::info(&format!("installing update {version}"));
    if let Err(e) = steps.install(bytes) {
        applog::error(&format!(
            "update {version} could not be installed: {e}; recording is off until Overworld restarts"
        ));
        return Ok(Outcome::InstallFailed(e.to_string()));
    }
    Ok(Outcome::Installed)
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
        match check_and_offer(&handle, &endpoint).await {
            Ok(Outcome::Installed) => handle.restart(),
            Ok(outcome) => {
                if let Some(notice) = outcome_notice(&outcome) {
                    app::notify(&handle, &notice);
                }
            }
            Err(e) => applog::warn(&format!("update check failed: {e}")),
        }
    });
}

/// [`run_update`] with the plugin and the app's dialog.
async fn check_and_offer(app: &AppHandle, endpoint: &str) -> Result<Outcome> {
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
        .map_err(update_error)?;
    let mut steps = PluginSteps {
        app,
        updater,
        update: None,
    };
    run_update(&mut steps, endpoint).await
}

fn update_error(e: tauri_plugin_updater::Error) -> AppError {
    AppError::Network(format!("update: {e}"))
}

struct PluginSteps<'a> {
    app: &'a AppHandle,
    updater: Updater,
    /// The update `check` found.
    update: Option<Update>,
}

impl PluginSteps<'_> {
    fn found(&self) -> Result<&Update> {
        self.update
            .as_ref()
            .ok_or_else(|| AppError::InvalidInput("no update was found to install".into()))
    }
}

impl UpdateSteps for PluginSteps<'_> {
    fn status(&self) -> RecorderStatus {
        // `Idle` if the app state is not there yet.
        app::state(self.app).map_or(RecorderStatus::Idle, |s| s.engine.status())
    }

    async fn check(&mut self) -> Result<Option<String>> {
        self.update = self.updater.check().await.map_err(update_error)?;
        Ok(self.update.as_ref().map(|u| u.version.clone()))
    }

    async fn ask(&mut self, version: &str) -> bool {
        ask_to_install(self.app, version).await
    }

    async fn download(&mut self) -> Result<Vec<u8>> {
        self.found()?
            .download(|_, _| {}, || {})
            .await
            .map_err(update_error)
    }

    fn install(&mut self, bytes: Vec<u8>) -> Result<()> {
        self.found()?
            .install(bytes)
            .map_err(|e| AppError::Io(io::Error::other(format!("update install: {e}"))))
    }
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

    fn buffering() -> RecorderStatus {
        RecorderStatus::Buffering {
            game: game(),
            encoder: VideoEncoder::Nvenc,
            audio: true,
            mic_live: false,
            missing_audio: vec![],
        }
    }

    /// Update steps from a script: the recorder status at each `status()` call in turn
    /// (the last one repeats), an available version, the user's answer.
    struct FakeSteps {
        statuses: Vec<RecorderStatus>,
        version: Option<String>,
        answer: bool,
        install_fails: bool,
        calls: Vec<String>,
        status_reads: std::cell::Cell<usize>,
    }

    impl FakeSteps {
        fn new(statuses: Vec<RecorderStatus>, answer: bool) -> Self {
            FakeSteps {
                statuses,
                version: Some("0.2.0".into()),
                answer,
                install_fails: false,
                calls: Vec::new(),
                status_reads: std::cell::Cell::new(0),
            }
        }
    }

    impl UpdateSteps for FakeSteps {
        fn status(&self) -> RecorderStatus {
            let read = self.status_reads.get();
            self.status_reads.set(read + 1);
            let i = read.min(self.statuses.len().saturating_sub(1));
            self.statuses.get(i).cloned().unwrap_or(RecorderStatus::Idle)
        }
        async fn check(&mut self) -> Result<Option<String>> {
            self.calls.push("check".into());
            Ok(self.version.clone())
        }
        async fn ask(&mut self, version: &str) -> bool {
            self.calls.push(format!("ask {version}"));
            self.answer
        }
        async fn download(&mut self) -> Result<Vec<u8>> {
            self.calls.push("download".into());
            Ok(vec![1, 2, 3])
        }
        fn install(&mut self, bytes: Vec<u8>) -> Result<()> {
            self.calls.push(format!("install {} bytes", bytes.len()));
            if self.install_fails {
                return Err(AppError::Io(io::Error::other("update install: access denied")));
            }
            Ok(())
        }
    }

    fn run(steps: &mut FakeSteps) -> Outcome {
        tauri::async_runtime::block_on(run_update(steps, ENDPOINT)).unwrap()
    }

    fn steps_only(steps: &FakeSteps) -> Vec<String> {
        steps.calls.clone()
    }

    #[test]
    fn idle_after_the_download_installs() {
        let mut steps = FakeSteps::new(vec![RecorderStatus::Idle], true);
        assert_eq!(run(&mut steps), Outcome::Installed);
        assert_eq!(
            steps_only(&steps),
            ["check", "ask 0.2.0", "download", "install 3 bytes"]
        );
    }

    #[test]
    fn a_failed_install_is_reported_as_its_own_outcome() {
        let mut steps = FakeSteps::new(vec![RecorderStatus::Idle], true);
        steps.install_fails = true;
        match run(&mut steps) {
            Outcome::InstallFailed(why) => assert!(why.contains("access denied"), "{why}"),
            other => panic!("expected InstallFailed, got {other:?}"),
        }
    }

    #[test]
    fn notices_for_a_postponed_update_and_a_failed_install() {
        assert_eq!(
            outcome_notice(&Outcome::Postponed).as_deref(),
            Some("Update postponed until you finish playing")
        );
        let failed = outcome_notice(&Outcome::InstallFailed("access denied".into())).unwrap();
        assert!(failed.contains("restart Overworld"), "{failed}");
        assert!(failed.contains("access denied"), "{failed}");
        for quiet in [
            Outcome::Skipped,
            Outcome::NoUpdate,
            Outcome::Declined,
            Outcome::Installed,
        ] {
            assert_eq!(outcome_notice(&quiet), None, "{quiet:?}");
        }
    }

    #[test]
    fn a_game_started_during_the_download_postpones_the_install() {
        for during in [buffering(), RecorderStatus::Paused { game: game() }] {
            // Idle before the check and after the answer; recording once downloaded.
            let mut steps = FakeSteps::new(
                vec![RecorderStatus::Idle, RecorderStatus::Idle, during],
                true,
            );
            assert_eq!(run(&mut steps), Outcome::Postponed);
            assert_eq!(steps_only(&steps), ["check", "ask 0.2.0", "download"]);
        }
    }

    #[test]
    fn a_game_recorded_before_the_check_skips_it() {
        let mut steps = FakeSteps::new(vec![buffering()], true);
        assert_eq!(run(&mut steps), Outcome::Skipped);
        assert!(steps_only(&steps).is_empty(), "{:?}", steps.calls);
    }

    #[test]
    fn a_game_started_while_asking_postpones_before_the_download() {
        let mut steps = FakeSteps::new(vec![RecorderStatus::Idle, buffering()], true);
        assert_eq!(run(&mut steps), Outcome::Postponed);
        assert_eq!(steps_only(&steps), ["check", "ask 0.2.0"]);
    }

    #[test]
    fn later_or_no_update_installs_nothing() {
        let mut later = FakeSteps::new(vec![RecorderStatus::Idle], false);
        assert_eq!(run(&mut later), Outcome::Declined);
        assert_eq!(steps_only(&later), ["check", "ask 0.2.0"]);
        let mut none = FakeSteps::new(vec![RecorderStatus::Idle], true);
        none.version = None;
        assert_eq!(run(&mut none), Outcome::NoUpdate);
        assert_eq!(steps_only(&none), ["check"]);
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
