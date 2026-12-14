//! In-app updates through Tauri's updater plugin, behind the sidebar's update button.
//!
//! - Where updates come from: `plugins.updater.endpoints` in `tauri.conf.json`, the static
//!   `latest.json` of the latest GitHub release ([`ENDPOINT`]). The public key that verifies
//!   update signatures is `plugins.updater.pubkey` there.
//! - Automatic checks (see `schedule.rs`) only discover: the button lights up. Nothing is
//!   downloaded or installed until the user presses "Update now" (see `flow.rs`).
//! - What an update is: the full signed NSIS installer of the new version (the same file as
//!   the manual download), verified with the public key, then run by the plugin in passive
//!   update mode (`/P /UPDATE /R`): a progress window, no wizard pages, no admin prompt (a
//!   per-user install), installed over the old version without uninstalling it (settings,
//!   clips and the library are untouched), and the new version is started afterwards.
//! - The install never starts while a game is being recorded, a clip is being saved, an editor
//!   export runs or the clips folder moves; it waits for the next safe moment.
//! - Before the installer starts, the new version's notes are stored so "What's new" can show
//!   them after the restart (see `whats_new.rs`).
//!
//! Developer switches, compiled into debug builds only: [`ENDPOINT_ENV`] replaces the endpoint
//! (e.g. a local test server), [`DRY_RUN_ENV`] stops before the installer runs, [`PRETEND_ENV`]
//! makes the check compare against another running version, and [`RELEASES_API_ENV`] replaces
//! the GitHub API address used for release notes.

pub mod flow;
pub mod machine;
pub mod schedule;
pub mod whats_new;

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use tauri::{AppHandle, Emitter, Manager};
use tauri_plugin_updater::{Update, UpdaterExt};

use crate::app;
use crate::applog;
use crate::error::{AppError, Result};
use flow::{CheckRun, Flow, InstallOutcome, Port};
use machine::{is_newer, Busy, CheckResult, UpdateInfo, UpdateState};
use schedule::{random_unit, Schedule};
use whats_new::Notes;

/// The update manifest of the latest published GitHub release.
pub const ENDPOINT: &str = "https://github.com/Iupin/overworld/releases/latest/download/latest.json";
/// Where the notes of a release are fetched from when none are stored.
pub const GITHUB_API: &str = "https://api.github.com";
/// Event with the button's [`UpdateState`].
pub const STATE_EVENT: &str = "update-state";
/// The manifest's platform key for this app.
pub const PLATFORM: &str = "windows-x86_64";

/// Debug builds only: the update manifest address to use instead of [`ENDPOINT`].
pub const ENDPOINT_ENV: &str = "OVERWORLD_UPDATE_ENDPOINT";
/// Debug builds only: set (not `0`) to download and verify an update but never install it.
pub const DRY_RUN_ENV: &str = "OVERWORLD_UPDATE_DRY_RUN";
/// Debug builds only: the running version the check compares against (e.g. `0.9.0`), so the
/// real installer of this version can be offered as an update in a test.
pub const PRETEND_ENV: &str = "OVERWORLD_UPDATE_PRETEND_VERSION";
/// Debug builds only: the GitHub API address used for release notes.
pub const RELEASES_API_ENV: &str = "OVERWORLD_RELEASES_API";

/// How long a check may take.
const CHECK_TIMEOUT: Duration = Duration::from_secs(30);
/// A download that receives nothing for this long fails.
const READ_TIMEOUT: Duration = Duration::from_secs(60);
/// How often a waiting install looks for its safe moment.
const WAIT_POLL: Duration = Duration::from_secs(3);

/// A developer switch's value: debug builds only, never in a release build.
#[cfg(debug_assertions)]
fn debug_switch(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|v| !v.trim().is_empty())
}
#[cfg(not(debug_assertions))]
fn debug_switch(_name: &str) -> Option<String> {
    None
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

/// The update manager, managed as Tauri state.
pub struct Updates {
    flow: Flow<PluginPort>,
    schedule: Mutex<Schedule>,
    started: Instant,
    wake: tokio::sync::Notify,
    waiting: AtomicBool,
    whats_new_file: PathBuf,
    /// Serialises read-modify-write of the "What's new" record (shared with the install).
    record: Arc<Mutex<()>>,
    api_base: String,
}

impl Updates {
    fn now(&self) -> Duration {
        self.started.elapsed()
    }

    pub fn state(&self) -> UpdateState {
        self.flow.state()
    }
}

/// Sets up updates: managed state, and the automatic checks on the async runtime (the first
/// one shortly after start-up; nothing here waits).
pub fn init(app: &AppHandle, data_dir: &Path) {
    let endpoint = debug_switch(ENDPOINT_ENV)
        .or_else(|| configured_endpoint(app.config().plugins.0.get("updater")));
    let endpoint = endpoint.and_then(|e| match tauri::Url::parse(&e) {
        Ok(url) => Some(url),
        Err(err) => {
            applog::warn(&format!("update endpoint {e} is not an address: {err}"));
            None
        }
    });
    let dry_run = app::detection_disabled(debug_switch(DRY_RUN_ENV).map(Into::into));
    let pretend = debug_switch(PRETEND_ENV);
    match &endpoint {
        Some(url) => applog::info(&format!("update checks from {url}")),
        None => applog::info("update checks off: no update endpoint is configured"),
    }
    if dry_run {
        applog::info(&format!("{DRY_RUN_ENV} is set: updates are downloaded and verified, never installed"));
    }
    if let Some(v) = &pretend {
        applog::info(&format!("{PRETEND_ENV} is set: update checks compare against version {v}"));
    }
    let whats_new_file = data_dir.join(whats_new::FILE_NAME);
    let record = Arc::new(Mutex::new(()));
    let port = PluginPort {
        app: app.clone(),
        endpoint,
        dry_run,
        pretend,
        found: Mutex::new(None),
        update: Mutex::new(None),
        bytes: Mutex::new(None),
        exit_started: Arc::new(AtomicBool::new(false)),
        whats_new_file: whats_new_file.clone(),
        record: record.clone(),
    };
    let updates = Updates {
        flow: Flow::new(port),
        schedule: Mutex::new(Schedule::starting_at(Duration::ZERO, random_unit())),
        started: Instant::now(),
        wake: tokio::sync::Notify::new(),
        waiting: AtomicBool::new(false),
        whats_new_file,
        record,
        api_base: debug_switch(RELEASES_API_ENV).unwrap_or_else(|| GITHUB_API.to_string()),
    };
    let enabled = updates.flow.port().endpoint.is_some();
    app.manage(updates);
    if enabled {
        let handle = app.clone();
        tauri::async_runtime::spawn(async move { run_schedule(handle).await });
    }
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

/// The automatic checks: when the timer is due, or when the window is shown and the last
/// check is old (or the last one failed). A failed automatic check is only logged, and the
/// next one comes soon (see `Schedule::failed`).
async fn run_schedule(app: AppHandle) {
    let Some(updates) = app.try_state::<Updates>() else { return };
    loop {
        let wait = lock(&updates.schedule).next_due().saturating_sub(updates.now());
        tokio::select! {
            _ = tokio::time::sleep(wait) => {}
            _ = updates.wake.notified() => {
                if !lock(&updates.schedule).due_on_show(updates.now()) {
                    continue;
                }
                applog::info("the window was shown and the last update check is old or failed: checking");
            }
        }
        let run = updates.flow.check(false).await;
        let mut schedule = lock(&updates.schedule);
        match run {
            CheckRun::Failed => {
                schedule.failed(updates.now());
                applog::info(&format!(
                    "next update check in {} min",
                    schedule.next_due().saturating_sub(updates.now()).as_secs() / 60
                ));
            }
            // Skipped (an update is downloading, waiting or installing) counts as checked, so
            // the timer does not spin.
            _ => schedule.checked(updates.now(), random_unit()),
        }
    }
}

/// The main window was shown: checks if the last check is older than the interval.
pub fn window_shown(app: &AppHandle) {
    if let Some(updates) = app.try_state::<Updates>() {
        updates.wake.notify_one();
    }
}

/// The button's current state.
pub fn state(app: &AppHandle) -> Result<UpdateState> {
    Ok(managed(app)?.state())
}

fn managed(app: &AppHandle) -> Result<tauri::State<'_, Updates>> {
    app.try_state::<Updates>()
        .ok_or_else(|| AppError::Io(std::io::Error::other("the app is still starting")))
}

/// The button was pressed with nothing found yet: checks now and shows the result (also an
/// error). Returns the state afterwards.
pub async fn check_now(app: &AppHandle) -> Result<UpdateState> {
    let updates = managed(app)?;
    // A failed press changes nothing in the schedule; a press that joined the automatic
    // check leaves the schedule to it.
    if updates.flow.check(true).await == CheckRun::Succeeded {
        lock(&updates.schedule).checked(updates.now(), random_unit());
    }
    Ok(updates.state())
}

/// "Later" while the install waits: it no longer installs by itself; the button offers the
/// update again. Returns the state afterwards.
pub fn later(app: &AppHandle) -> Result<UpdateState> {
    let updates = managed(app)?;
    updates.flow.later();
    Ok(updates.state())
}

/// First-run setup finished: this version's notes are not "new" to a fresh install.
pub fn setup_completed(app: &AppHandle) {
    if let Ok(updates) = managed(app) {
        let current = current_version(app);
        change_record(&updates, |r| r.setup_completed(&current));
    }
}

/// "Update now" (also Retry, and a press while the install waits): runs in the background;
/// progress and the result arrive as [`STATE_EVENT`].
pub fn update_now(app: &AppHandle) -> Result<()> {
    managed(app)?;
    let handle = app.clone();
    tauri::async_runtime::spawn(async move {
        let Ok(updates) = managed(&handle) else { return };
        if let InstallOutcome::Waiting(_) = updates.flow.update_now().await {
            wait_for_safe_moment(&handle);
        }
    });
    Ok(())
}

/// Polls until the waiting install can start (or the state moves on).
fn wait_for_safe_moment(app: &AppHandle) {
    let Ok(updates) = managed(app) else { return };
    if updates.waiting.swap(true, Ordering::SeqCst) {
        return;
    }
    let handle = app.clone();
    tauri::async_runtime::spawn(async move {
        let Ok(updates) = managed(&handle) else { return };
        loop {
            tokio::time::sleep(WAIT_POLL).await;
            if !matches!(updates.flow.try_install(), InstallOutcome::Waiting(_)) {
                break;
            }
        }
        updates.waiting.store(false, Ordering::SeqCst);
    });
}

// ---- What's new ----

/// The running version.
fn current_version(app: &AppHandle) -> String {
    app.package_info().version.to_string()
}

/// Whether the app should show its window at start even if started in the tray: it has just
/// been updated and the new version's notes are waiting.
pub fn just_updated(data_dir: &Path, current: &str) -> bool {
    whats_new::load(&data_dir.join(whats_new::FILE_NAME)).just_updated_to(current)
}

/// The notes to show once at this start, if any (never before setup is complete). Without
/// stored notes it fetches them from the GitHub release; a failure shows nothing and is
/// tried again at the next start, a few times at most.
pub async fn whats_new_at_startup(app: &AppHandle) -> Result<Option<Notes>> {
    let updates = managed(app)?;
    let setup_complete = app::state(app)?.settings().setup_complete;
    let current = current_version(app);
    let decision = {
        let _guard = lock(&updates.record);
        whats_new::load(&updates.whats_new_file).startup(&current, setup_complete)
    };
    match decision {
        whats_new::Startup::Nothing => Ok(None),
        whats_new::Startup::Show(notes) => Ok(Some(notes)),
        whats_new::Startup::Fetch => match whats_new::fetch_notes(&updates.api_base, &current).await {
            Ok(text) => {
                let notes = Notes { version: current, notes: text };
                change_record(&updates, |r| r.remember(notes.clone()));
                Ok(Some(notes))
            }
            Err(e) => {
                applog::info(&format!("release notes of {current} not fetched: {e}"));
                change_record(&updates, |r| r.fetch_failed(&current));
                Ok(None)
            }
        },
    }
}

/// The notes of `version` were shown and dismissed: they do not show again.
pub fn whats_new_seen(app: &AppHandle, version: &str) -> Result<()> {
    let updates = managed(app)?;
    change_record(&updates, |r| r.acknowledge(version));
    Ok(())
}

/// The running version's notes, for About: stored ones, else fetched from the release.
pub async fn whats_new_current(app: &AppHandle) -> Result<Notes> {
    let updates = managed(app)?;
    let current = current_version(app);
    let stored = {
        let _guard = lock(&updates.record);
        whats_new::load(&updates.whats_new_file).notes_for(&current).cloned()
    };
    if let Some(notes) = stored {
        return Ok(notes);
    }
    match whats_new::fetch_notes(&updates.api_base, &current).await {
        Ok(text) => {
            let notes = Notes { version: current, notes: text };
            change_record(&updates, |r| r.remember(notes.clone()));
            Ok(notes)
        }
        Err(e) => {
            applog::info(&format!("release notes of {current} not fetched: {e}"));
            Err(AppError::Network(
                "The release notes could not be loaded. Check your internet connection and try again.".into(),
            ))
        }
    }
}

fn change_record(updates: &Updates, change: impl FnOnce(&mut whats_new::Record)) {
    let _guard = lock(&updates.record);
    let mut record = whats_new::load(&updates.whats_new_file);
    change(&mut record);
    if let Err(e) = whats_new::save(&updates.whats_new_file, &record) {
        applog::warn(&format!("cannot write {}: {e}", updates.whats_new_file.display()));
    }
}

// ---- The plugin ----

struct PluginPort {
    app: AppHandle,
    endpoint: Option<tauri::Url>,
    dry_run: bool,
    pretend: Option<String>,
    /// What the last check found, until the flow applies it ([`Port::adopt`]).
    found: Mutex<Option<Option<Update>>>,
    /// The update to download and install.
    update: Mutex<Option<Update>>,
    /// Its verified installer, once downloaded.
    bytes: Mutex<Option<Vec<u8>>>,
    /// The plugin ran the before-exit hook: recording and the watcher are stopped.
    exit_started: Arc<AtomicBool>,
    whats_new_file: PathBuf,
    record: Arc<Mutex<()>>,
}

/// What the user reads when the installer did not start. `recording_stopped`: the app had
/// already stopped recording for the installer, so only a restart brings it back.
pub fn install_failure_message(error: &str, recording_stopped: bool) -> String {
    if recording_stopped {
        format!("The update could not be installed ({error}). Please restart Overworld: recording is off until you do.")
    } else {
        format!("The update could not be installed ({error}). Try again, or download it from the release page.")
    }
}

/// The plugin's error in plain words for the user (the details go to the log).
pub fn plain_error(e: &tauri_plugin_updater::Error) -> String {
    use tauri_plugin_updater::Error as E;
    match e {
        // The manifest arrived but is not valid JSON.
        E::Reqwest(r) if r.is_decode() => {
            "The update information on GitHub could not be read. Try again later.".into()
        }
        E::Reqwest(_) | E::Network(_) => {
            "Could not reach GitHub. Check your internet connection and try again.".into()
        }
        E::ReleaseNotFound => "No update information was found on GitHub. Try again later.".into(),
        E::Minisign(_)
        | E::Base64(_)
        | E::SignatureUtf8(_)
        | E::SignedVersionMismatch { .. }
        | E::MissingSignedVersion => {
            "The downloaded update did not pass its signature check, so it was not installed.".into()
        }
        E::Serialization(_)
        | E::Semver(_)
        | E::UrlParse(_)
        | E::TargetNotFound(_)
        | E::TargetsNotFound(_) => {
            "The update information on GitHub could not be read. Try again later.".into()
        }
        other => format!("The update failed: {other}"),
    }
}

/// What the UI shows of a found update. `size` is the manifest's own `size` field of this
/// platform (written by scripts/make-release.ps1; the plugin ignores it).
pub fn update_info(
    version: &str,
    current_version: &str,
    notes: Option<&str>,
    raw_json: &serde_json::Value,
) -> UpdateInfo {
    UpdateInfo {
        version: version.to_string(),
        current_version: current_version.to_string(),
        notes: notes.map(str::to_string).filter(|n| !n.trim().is_empty()),
        date: raw_json.get("pub_date").and_then(|d| d.as_str()).map(str::to_string),
        size: raw_json
            .get("platforms")
            .and_then(|p| p.get(PLATFORM))
            .and_then(|p| p.get("size"))
            .and_then(|s| s.as_u64()),
    }
}

impl PluginPort {
    fn current_version(&self) -> String {
        self.pretend.clone().unwrap_or_else(|| current_version(&self.app))
    }
}

impl Port for PluginPort {
    fn busy(&self) -> Option<Busy> {
        app::update_busy(&self.app)
    }

    async fn check(&self) -> CheckResult {
        let Some(endpoint) = self.endpoint.clone() else {
            return CheckResult::Failed("Update checks are off in this build.".into());
        };
        let exit_handle = self.app.clone();
        let exit_started = self.exit_started.clone();
        let mut builder = self
            .app
            .updater_builder()
            .timeout(CHECK_TIMEOUT)
            .configure_client(|client| client.read_timeout(READ_TIMEOUT))
            // The installer closes the app: stop the watcher and any recording first.
            .on_before_exit(move || {
                exit_started.store(true, Ordering::SeqCst);
                app::before_update_exit(&exit_handle);
            });
        if let Some(pretend) = self.pretend.clone() {
            builder = builder.version_comparator(move |_, release| is_newer(&release.version.to_string(), &pretend));
        }
        let updater = match builder.endpoints(vec![endpoint]).and_then(|b| b.build()) {
            Ok(updater) => updater,
            Err(e) => {
                applog::warn(&format!("updater not built: {e}"));
                return CheckResult::Failed(plain_error(&e));
            }
        };
        match updater.check().await {
            Ok(Some(update)) => {
                let info = update_info(
                    &update.version,
                    &self.current_version(),
                    update.body.as_deref(),
                    &update.raw_json,
                );
                *lock(&self.found) = Some(Some(update));
                CheckResult::Found(info)
            }
            Ok(None) => {
                *lock(&self.found) = Some(None);
                CheckResult::NoUpdate { current: self.current_version() }
            }
            Err(e) => {
                applog::warn(&format!("update check: {e}"));
                CheckResult::Failed(plain_error(&e))
            }
        }
    }

    fn adopt(&self) {
        if let Some(found) = lock(&self.found).take() {
            *lock(&self.update) = found;
            *lock(&self.bytes) = None;
        }
    }

    async fn download(&self, mut on_chunk: impl FnMut(u64, Option<u64>) + Send) -> std::result::Result<(), String> {
        let Some(update) = lock(&self.update).clone() else {
            return Err("No update was found to download. Check for updates again.".into());
        };
        // `download` verifies the signature (and the signed version) before returning.
        match update.download(|chunk, total| on_chunk(chunk as u64, total), || {}).await {
            Ok(bytes) => {
                applog::info(&format!(
                    "update {} downloaded ({} bytes) and its signature verified",
                    update.version,
                    bytes.len()
                ));
                *lock(&self.bytes) = Some(bytes);
                Ok(())
            }
            Err(e) => {
                applog::warn(&format!("update download: {e}"));
                Err(plain_error(&e))
            }
        }
    }

    fn install(&self, info: &UpdateInfo) -> std::result::Result<(), String> {
        if self.dry_run {
            applog::info(&format!(
                "dry run ({DRY_RUN_ENV}): update {} is downloaded and verified; not installed",
                info.version
            ));
            return Ok(());
        }
        let (Some(update), Some(bytes)) = (lock(&self.update).clone(), lock(&self.bytes).clone()) else {
            return Err("The update is no longer there. Check for updates again.".into());
        };
        // Stored first: after the restart the new version shows them, even offline.
        let record_guard = lock(&self.record);
        let previous = whats_new::load(&self.whats_new_file);
        if let Some(notes) = &info.notes {
            let mut record = previous.clone();
            record.remember(Notes { version: info.version.clone(), notes: notes.clone() });
            if let Err(e) = whats_new::save(&self.whats_new_file, &record) {
                applog::warn(&format!("release notes not stored: {e}"));
            }
        }
        drop(record_guard);
        self.exit_started.store(false, Ordering::SeqCst);
        // On Windows this starts the installer and exits; it returns only on failure.
        match update.install(bytes) {
            Ok(()) => Ok(()),
            Err(e) => {
                // Not installed: no notes to show at the next start.
                {
                    let _guard = lock(&self.record);
                    let _ = whats_new::save(&self.whats_new_file, &previous);
                }
                applog::error(&format!("update install: {e}"));
                Err(install_failure_message(&e.to_string(), self.exit_started.load(Ordering::SeqCst)))
            }
        }
    }

    fn publish(&self, state: &UpdateState) {
        let _ = self.app.emit(STATE_EVENT, state);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_install_failure_says_recording_is_off_only_when_it_was_stopped() {
        let before = install_failure_message("signature", false);
        assert!(before.contains("signature"), "{before}");
        assert!(!before.contains("recording is off"), "{before}");
        let after = install_failure_message("access denied", true);
        assert!(after.contains("recording is off until you do"), "{after}");
    }

    #[test]
    fn an_unreadable_manifest_is_not_called_a_network_problem() {
        use crate::ffmpeg::fetch::test_server::{start, Reply};
        let server = start(|_| Reply::Full(200, vec![("Content-Type".into(), "application/json".into())], b"{ not json".to_vec()));
        let url = format!("{}/latest.json", server.base);
        let err = tauri::async_runtime::block_on(async {
            reqwest::get(url).await.unwrap().json::<serde_json::Value>().await.unwrap_err()
        });
        assert!(err.is_decode());
        let message = plain_error(&tauri_plugin_updater::Error::Reqwest(err));
        assert_eq!(message, "The update information on GitHub could not be read. Try again later.");
        let offline = tauri::async_runtime::block_on(async { reqwest::get("http://127.0.0.1:9/x").await.unwrap_err() });
        assert!(plain_error(&tauri_plugin_updater::Error::Reqwest(offline)).starts_with("Could not reach GitHub"));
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

    /// The shipped configuration: the GitHub endpoint, the public key, the signed version
    /// required, NSIS installing passively, and signed updater artifacts built.
    #[test]
    fn shipped_config_checks_github_with_our_key() {
        let conf: serde_json::Value =
            serde_json::from_str(include_str!("../../tauri.conf.json")).unwrap();
        let updater = &conf["plugins"]["updater"];
        assert!(updater["pubkey"].as_str().is_some_and(|k| k.len() > 40));
        assert_eq!(configured_endpoint(Some(updater)).as_deref(), Some(ENDPOINT));
        assert_eq!(
            ENDPOINT,
            "https://github.com/Iupin/overworld/releases/latest/download/latest.json"
        );
        // A replayed manifest cannot pair a new version number with an old signed installer.
        assert_eq!(updater["requireSignedVersion"], true);
        assert_eq!(updater["windows"]["installMode"], "passive");
        assert!(updater.get("dangerousInsecureTransportProtocol").is_none());
        assert_eq!(conf["bundle"]["createUpdaterArtifacts"], true);
    }

    #[test]
    fn the_found_update_shows_its_notes_date_and_size() {
        let raw = serde_json::json!({
            "version": "1.0.1",
            "notes": "## New",
            "pub_date": "2026-12-20T10:00:00Z",
            "platforms": { "windows-x86_64": { "signature": "s", "url": "https://x/y.exe", "size": 52_000_000u64 } }
        });
        let info = update_info("1.0.1", "1.0.0", Some("## New"), &raw);
        assert_eq!(info.version, "1.0.1");
        assert_eq!(info.current_version, "1.0.0");
        assert_eq!(info.notes.as_deref(), Some("## New"));
        assert_eq!(info.date.as_deref(), Some("2026-12-20T10:00:00Z"));
        assert_eq!(info.size, Some(52_000_000));
        let bare = update_info("1.0.1", "1.0.0", Some("  "), &serde_json::json!({ "version": "1.0.1" }));
        assert_eq!((bare.notes, bare.date, bare.size), (None, None, None));
    }

    #[test]
    fn plugin_errors_read_plainly() {
        use tauri_plugin_updater::Error as E;
        assert!(plain_error(&E::ReleaseNotFound).contains("No update information"));
        assert!(plain_error(&E::Network("x".into())).contains("internet connection"));
        assert!(plain_error(&E::MissingSignedVersion).contains("signature check"));
        assert!(plain_error(&E::SignedVersionMismatch { signed: "1.0.0".into(), announced: "1.0.1".into() })
            .contains("signature check"));
        assert!(plain_error(&E::TargetNotFound("windows-x86_64".into())).contains("could not be read"));
    }

    /// Checks the release files made by scripts/make-release.ps1 (`release/v<version>/`, not in
    /// git), the way the plugin will: the signature in `latest.json` verifies the installer
    /// with the public key in tauri.conf.json, its trusted comment carries this version and
    /// file, and the manifest's address, size and version match the files. Run after a release
    /// build: `cargo test --lib release_files -- --ignored`.
    #[test]
    #[ignore = "needs the release files of a signed build"]
    fn release_files_verify_with_our_public_key() {
        use base64::Engine as _;
        let b64 = base64::engine::general_purpose::STANDARD;
        let conf: serde_json::Value =
            serde_json::from_str(include_str!("../../tauri.conf.json")).unwrap();
        let version = conf["version"].as_str().unwrap();
        // scripts/make-release.ps1 names its output folder; else the default one.
        let dir = std::env::var_os("OVERWORLD_RELEASE_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("../release/v{version}")));
        let manifest: serde_json::Value =
            serde_json::from_slice(&std::fs::read(dir.join("latest.json")).unwrap()).unwrap();
        assert_eq!(manifest["version"], version);
        let entry = &manifest["platforms"][PLATFORM];
        let name = format!("Overworld_{version}_x64-setup.exe");
        assert_eq!(
            entry["url"].as_str().unwrap(),
            format!("https://github.com/Iupin/overworld/releases/download/v{version}/{name}")
        );
        let installer = std::fs::read(dir.join(&name)).unwrap();
        assert_eq!(entry["size"].as_u64(), Some(installer.len() as u64));
        let sig_file = std::fs::read_to_string(dir.join(format!("{name}.sig"))).unwrap();
        assert_eq!(entry["signature"].as_str().unwrap(), sig_file.trim());

        let pubkey = String::from_utf8(b64.decode(conf["plugins"]["updater"]["pubkey"].as_str().unwrap()).unwrap()).unwrap();
        let public_key = minisign_verify::PublicKey::decode(&pubkey).unwrap();
        let signature_text = String::from_utf8(b64.decode(entry["signature"].as_str().unwrap()).unwrap()).unwrap();
        let signature = minisign_verify::Signature::decode(&signature_text).unwrap();
        public_key.verify(&installer, &signature, true).expect("the signature verifies");
        let comment = signature.trusted_comment();
        assert!(comment.split('\t').any(|f| f == format!("version:{version}")), "{comment}");
        assert!(comment.split('\t').any(|f| f == format!("file:{name}")), "{comment}");
        // And a single changed byte does not.
        let mut tampered = installer;
        let last = tampered.len() - 1;
        tampered[last] ^= 1;
        assert!(public_key.verify(&tampered, &signature, true).is_err());
    }

    /// Runs scripts/make-release.ps1 on a fake build (a fake installer and a signature file
    /// shaped like the build's) and returns its exit success and the output folder.
    #[cfg(windows)]
    fn run_make_release(version: &str, signed_version: &str, notes: &str) -> (bool, tempfile::TempDir) {
        run_make_release_with(version, signed_version, notes, None).0
    }

    /// The same. `cargo`: `None` runs it with `-NoSignatureCheck` (the fake signature cannot
    /// verify); `Some((stdout, exit code))` runs the signature step against a stand-in for
    /// cargo that prints `stdout` and exits with that code (a nested `cargo test` cannot
    /// rebuild the test binary that is running). Also returns the script's output.
    #[cfg(windows)]
    fn run_make_release_with(
        version: &str,
        signed_version: &str,
        notes: &str,
        cargo: Option<(&str, i32)>,
    ) -> ((bool, tempfile::TempDir), String) {
        use base64::Engine as _;
        let dir = tempfile::tempdir().unwrap();
        let bundle = dir.path().join("bundle");
        std::fs::create_dir_all(&bundle).unwrap();
        let name = format!("Overworld_{version}_x64-setup.exe");
        std::fs::write(bundle.join(&name), b"MZ fake installer").unwrap();
        let sig_text = format!(
            "untrusted comment: signature from tauri secret key\nRUTfake\ntrusted comment: timestamp:1797229389\tfile:{name}\tversion:{signed_version}\nglobalsig\n"
        );
        let sig = base64::engine::general_purpose::STANDARD.encode(sig_text);
        std::fs::write(bundle.join(format!("{name}.sig")), &sig).unwrap();
        let notes_file = dir.path().join("notes.md");
        std::fs::write(&notes_file, notes).unwrap();
        let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("../scripts/make-release.ps1");
        let mut command = std::process::Command::new("powershell");
        command
            .args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-File"])
            .arg(&script)
            .args(["-Version", version, "-NoSourceChecks", "-BundleDir"])
            .arg(&bundle)
            .arg("-OutDir")
            .arg(dir.path().join("out"))
            .arg("-NotesFile")
            .arg(&notes_file);
        match cargo {
            None => {
                command.arg("-NoSignatureCheck");
            }
            Some((stdout, code)) => {
                std::fs::write(dir.path().join("cargo-out.txt"), stdout).unwrap();
                let fake = dir.path().join("fake-cargo.cmd");
                std::fs::write(&fake, format!("@echo off\r\ntype \"%~dp0cargo-out.txt\"\r\nexit /b {code}\r\n")).unwrap();
                command.arg("-CargoExe").arg(&fake);
            }
        }
        let output = command.output().unwrap();
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        ((output.status.success(), dir), text)
    }

    /// latest.json generation: the version, the notes file's text (line ends normalised,
    /// non-ASCII kept), an RFC 3339 date, the .sig text, the exact download address of the
    /// uploaded installer and its size; the plugin's own type reads it.
    #[cfg(windows)]
    #[test]
    fn make_release_writes_a_manifest_the_updater_reads() {
        let notes = "## Recording & clipping\r\n- Save the last moments — with one key\r\n- `code` <b>\r\n";
        let (ok, dir) = run_make_release("9.8.7", "9.8.7", notes);
        assert!(ok, "make-release.ps1 failed");
        let out = dir.path().join("out");
        let name = "Overworld_9.8.7_x64-setup.exe";
        assert!(out.join(name).is_file() && out.join(format!("{name}.sig")).is_file());
        let text = std::fs::read(out.join("latest.json")).unwrap();
        assert!(!text.starts_with(&[0xEF, 0xBB, 0xBF]), "no byte order mark");
        let raw: serde_json::Value = serde_json::from_slice(&text).unwrap();
        assert_eq!(raw["version"], "9.8.7");
        assert_eq!(
            raw["notes"],
            "## Recording & clipping\n- Save the last moments — with one key\n- `code` <b>"
        );
        let entry = &raw["platforms"][PLATFORM];
        assert_eq!(
            entry["url"],
            format!("https://github.com/Iupin/overworld/releases/download/v9.8.7/{name}")
        );
        assert_eq!(entry["size"], 17);
        assert_eq!(
            entry["signature"].as_str().unwrap(),
            std::fs::read_to_string(out.join(format!("{name}.sig"))).unwrap().trim()
        );
        let release: tauri_plugin_updater::RemoteRelease = serde_json::from_value(raw.clone()).unwrap();
        assert!(release.pub_date.is_some(), "pub_date is RFC 3339");
        let info = update_info("9.8.7", "1.0.0", release.notes.as_deref(), &raw);
        assert_eq!(info.size, Some(17));
    }

    /// Without `-NoSignatureCheck` the script verifies the signature cryptographically (with
    /// the public key in tauri.conf.json) and refuses one that does not verify, even when its
    /// trusted comment names the right file and version.
    #[cfg(windows)]
    #[test]
    fn make_release_refuses_a_signature_that_does_not_verify() {
        let failed = "running 1 test\ntest updater::tests::release_files_verify_with_our_public_key ... FAILED\n\ntest result: FAILED. 0 passed; 1 failed; 0 ignored\n";
        let ((ok, _dir), output) = run_make_release_with("9.8.7", "9.8.7", "notes", Some((failed, 101)));
        assert!(!ok, "{output}");
        assert!(output.contains("signature does not verify"), "{output}");
        assert!(!output.contains("Signature verified"), "{output}");
    }

    /// And the passing case, so the two refusals above are not refusing everything.
    #[cfg(windows)]
    #[test]
    fn make_release_accepts_the_signature_test_passing_once() {
        let passed = "running 1 test\ntest updater::tests::release_files_verify_with_our_public_key ... ok\n\ntest result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 870 filtered out\n";
        let ((ok, _dir), output) = run_make_release_with("9.8.7", "9.8.7", "notes", Some((passed, 0)));
        assert!(ok, "{output}");
        assert!(output.contains("Signature verified"), "{output}");
    }

    /// The signature check counts only if exactly the expected test ran and passed: a
    /// renamed or moved test (zero tests run, exit code 0) must not read as "verified".
    #[cfg(windows)]
    #[test]
    fn make_release_fails_when_the_signature_test_does_not_run() {
        let none = "running 0 tests\n\ntest result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 871 filtered out\n";
        let ((ok, _dir), output) = run_make_release_with("9.8.7", "9.8.7", "notes", Some((none, 0)));
        assert!(!ok, "{output}");
        assert!(output.contains("did not run"), "{output}");
        assert!(!output.contains("Signature verified"), "{output}");
    }

    #[cfg(windows)]
    #[test]
    fn make_release_refuses_a_signature_for_another_version() {
        let (ok, dir) = run_make_release("9.8.7", "9.8.6", "notes");
        assert!(!ok);
        assert!(!dir.path().join("out").join("latest.json").exists());
    }

    /// The manifest scripts/make-release.ps1 writes is one the plugin reads (static format,
    /// this platform, RFC 3339 date), and the extra `size` field does not disturb it.
    #[test]
    fn a_release_manifest_parses_with_the_plugins_own_type() {
        let raw = serde_json::json!({
            "version": "1.0.0",
            "notes": "Notes",
            "pub_date": "2026-12-14T12:00:00Z",
            "platforms": { PLATFORM: {
                "signature": "c2ln",
                "url": "https://github.com/Iupin/overworld/releases/download/v1.0.0/Overworld_1.0.0_x64-setup.exe",
                "size": 1u64
            } }
        });
        let release: tauri_plugin_updater::RemoteRelease = serde_json::from_value(raw).unwrap();
        assert_eq!(release.version.to_string(), "1.0.0");
        assert!(release.pub_date.is_some());
        assert_eq!(
            release.download_url(PLATFORM).unwrap().as_str(),
            "https://github.com/Iupin/overworld/releases/download/v1.0.0/Overworld_1.0.0_x64-setup.exe"
        );
    }
}
