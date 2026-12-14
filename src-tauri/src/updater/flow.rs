//! Drives the update state machine (`machine.rs`) through a [`Port`]: the plugin and the app
//! in `mod.rs`, a script in the tests.
//!
//! - [`Flow::check`]: discovers only. It never downloads or installs.
//! - [`Flow::update_now`]: what "Update now" (and Retry, and a press while waiting) does:
//!   download with progress and verify, then install unless the app is busy, in which case
//!   it waits ([`Flow::try_install`] runs again at the next safe moment).

use std::future::Future;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard};

use super::machine::{Busy, CheckResult, ProgressThrottle, UpdateInfo, UpdateState};
use crate::applog;

/// What the flow needs from the outside world.
pub trait Port: Send + Sync {
    /// What keeps an install from starting now, if anything.
    fn busy(&self) -> Option<Busy>;
    /// Asks the update endpoint. Keeps the update it found for `download`.
    fn check(&self) -> impl Future<Output = CheckResult> + Send;
    /// Downloads and verifies the update found by the last `check`, reporting each chunk's
    /// size and the total if known. Keeps the verified bytes for `install`.
    fn download(
        &self,
        on_chunk: impl FnMut(u64, Option<u64>) + Send,
    ) -> impl Future<Output = Result<(), String>> + Send;
    /// Records the notes to show after the restart, then starts the installer, which closes
    /// the app and starts the new version. Returns only if it did not start (or in a dry run).
    fn install(&self, info: &UpdateInfo) -> Result<(), String>;
    /// Tells the UI.
    fn publish(&self, state: &UpdateState);
}

/// How an `update_now` or `try_install` ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InstallOutcome {
    /// There was nothing to download or install in this state.
    Nothing,
    /// The download failed (the state says why).
    DownloadFailed,
    /// Downloaded; the install waits for the app to be idle.
    Waiting(Busy),
    /// The installer was started (the app is closing), or a dry run stopped here.
    Started,
    /// The installer could not be started (the state says why).
    InstallFailed,
}

pub struct Flow<P: Port> {
    port: P,
    state: Mutex<UpdateState>,
    checking: AtomicBool,
    downloading: AtomicBool,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

/// Clears an "in progress" flag however the step ends.
struct Running<'a>(&'a AtomicBool);
impl Drop for Running<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}
fn begin(flag: &AtomicBool) -> Option<Running<'_>> {
    (!flag.swap(true, Ordering::SeqCst)).then_some(Running(flag))
}

impl<P: Port> Flow<P> {
    pub fn new(port: P) -> Self {
        Flow {
            port,
            state: Mutex::new(UpdateState::Idle),
            checking: AtomicBool::new(false),
            downloading: AtomicBool::new(false),
        }
    }

    pub fn port(&self) -> &P {
        &self.port
    }

    pub fn state(&self) -> UpdateState {
        lock(&self.state).clone()
    }

    fn set(&self, state: UpdateState) {
        *lock(&self.state) = state.clone();
        self.port.publish(&state);
    }

    /// Sets `next` only if the state is still `expected` (another step may have moved on).
    fn replace_if(&self, expected: &UpdateState, next: UpdateState) -> bool {
        let mut guard = lock(&self.state);
        if *guard != *expected {
            return false;
        }
        *guard = next.clone();
        drop(guard);
        self.port.publish(&next);
        true
    }

    /// One check. `manual`: the user pressed the button, so it shows "checking", then "up to
    /// date" or the error; an automatic check shows only a found update. Returns false if no
    /// check ran (one is running, or an update is downloading, waiting or installing).
    pub async fn check(&self, manual: bool) -> bool {
        let Some(_running) = begin(&self.checking) else {
            return false;
        };
        let before = self.state();
        if !before.may_check() {
            return false;
        }
        let shown = if manual {
            self.set(UpdateState::Checking);
            UpdateState::Checking
        } else {
            before.clone()
        };
        let result = self.port.check().await;
        match &result {
            CheckResult::Found(info) => applog::info(&format!("update {} available", info.version)),
            CheckResult::NoUpdate { current } => applog::info(&format!("no update available ({current} is the latest)")),
            CheckResult::Failed(why) => applog::warn(&format!(
                "{} update check failed: {why}",
                if manual { "manual" } else { "automatic" }
            )),
        }
        let next = UpdateState::after_check(&shown, manual, result);
        // "Update now" may have been pressed meanwhile (an automatic check runs quietly).
        if next != shown {
            self.replace_if(&shown, next);
        }
        true
    }

    /// "Update now": downloads and verifies the update, then installs it unless the app is
    /// busy. While waiting, a press tries the install again at once.
    pub async fn update_now(&self) -> InstallOutcome {
        let state = self.state();
        if let UpdateState::Waiting { .. } = state {
            return self.try_install();
        }
        let Some(info) = state.downloadable().cloned() else {
            return InstallOutcome::Nothing;
        };
        let Some(_running) = begin(&self.downloading) else {
            return InstallOutcome::Nothing;
        };
        applog::info(&format!("downloading update {}", info.version));
        let start = UpdateState::Downloading { info: info.clone(), downloaded: 0, total: info.size };
        if !self.replace_if(&state, start) {
            return InstallOutcome::Nothing;
        }
        let mut throttle = ProgressThrottle::default();
        let result = self
            .port
            .download(|chunk, total| {
                let total = total.or(info.size);
                if let Some(downloaded) = throttle.add(chunk, total) {
                    self.set(UpdateState::Downloading { info: info.clone(), downloaded, total });
                }
            })
            .await;
        if let Err(message) = result {
            applog::warn(&format!("update {} download failed: {message}", info.version));
            self.set(UpdateState::Error { message, info: Some(info) });
            return InstallOutcome::DownloadFailed;
        }
        applog::info(&format!("update {} downloaded and verified", info.version));
        self.install_or_wait(info, None)
    }

    /// Installs the downloaded update now unless the app is busy; then it (keeps) waiting.
    pub fn try_install(&self) -> InstallOutcome {
        let UpdateState::Waiting { info, reason, .. } = self.state() else {
            return InstallOutcome::Nothing;
        };
        self.install_or_wait(info, Some(reason))
    }

    /// `waited`: the reason the install was waiting for until now, if it was.
    fn install_or_wait(&self, info: UpdateInfo, waited: Option<Busy>) -> InstallOutcome {
        if let Some(busy) = self.port.busy() {
            if waited != Some(busy) {
                applog::info(&format!("update {} waits: {}", info.version, busy.waiting_text()));
            }
            self.set(UpdateState::Waiting {
                info,
                reason: busy,
                message: busy.waiting_text().into(),
            });
            return InstallOutcome::Waiting(busy);
        }
        self.set(UpdateState::Installing { info: info.clone() });
        applog::info(&format!("installing update {}", info.version));
        match self.port.install(&info) {
            Ok(()) => InstallOutcome::Started,
            Err(message) => {
                applog::error(&format!("update {} could not be installed: {message}", info.version));
                self.set(UpdateState::Error { message, info: Some(info) });
                InstallOutcome::InstallFailed
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    fn info(version: &str) -> UpdateInfo {
        UpdateInfo {
            version: version.into(),
            current_version: "1.0.0".into(),
            notes: Some("## New\n- Faster".into()),
            date: None,
            size: Some(300),
        }
    }

    /// A scripted port: the check's result, the download's chunks or failure, the busy
    /// reasons in turn (the last one repeats), and a log of every call and published state.
    struct Script {
        check: Mutex<CheckResult>,
        chunks: Vec<u64>,
        download_fails: Option<String>,
        install_fails: Option<String>,
        busy: Mutex<Vec<Option<Busy>>>,
        calls: Mutex<Vec<String>>,
        published: Mutex<Vec<UpdateState>>,
    }

    impl Script {
        fn new(check: CheckResult) -> Self {
            Script {
                check: Mutex::new(check),
                chunks: vec![100, 100, 100],
                download_fails: None,
                install_fails: None,
                busy: Mutex::new(vec![None]),
                calls: Mutex::new(Vec::new()),
                published: Mutex::new(Vec::new()),
            }
        }
        fn calls(&self) -> Vec<String> {
            lock(&self.calls).clone()
        }
        fn published(&self) -> Vec<UpdateState> {
            lock(&self.published).clone()
        }
    }

    impl Port for Script {
        fn busy(&self) -> Option<Busy> {
            let mut busy = lock(&self.busy);
            if busy.len() > 1 {
                busy.remove(0)
            } else {
                busy[0]
            }
        }
        async fn check(&self) -> CheckResult {
            lock(&self.calls).push("check".into());
            lock(&self.check).clone()
        }
        async fn download(&self, mut on_chunk: impl FnMut(u64, Option<u64>) + Send) -> Result<(), String> {
            lock(&self.calls).push("download".into());
            for c in &self.chunks {
                on_chunk(*c, None);
            }
            match &self.download_fails {
                Some(why) => Err(why.clone()),
                None => Ok(()),
            }
        }
        fn install(&self, info: &UpdateInfo) -> Result<(), String> {
            lock(&self.calls).push(format!("install {}", info.version));
            match &self.install_fails {
                Some(why) => Err(why.clone()),
                None => Ok(()),
            }
        }
        fn publish(&self, state: &UpdateState) {
            lock(&self.published).push(state.clone());
        }
    }

    fn run<T>(f: impl Future<Output = T>) -> T {
        tauri::async_runtime::block_on(f)
    }

    fn found() -> CheckResult {
        CheckResult::Found(info("1.0.1"))
    }

    #[test]
    fn an_automatic_check_only_marks_the_button() {
        let flow = Flow::new(Script::new(found()));
        assert!(run(flow.check(false)));
        assert_eq!(flow.state(), UpdateState::Available { info: info("1.0.1") });
        // Discovered only: nothing downloaded or installed.
        assert_eq!(flow.port().calls(), ["check"]);
        // No "checking" spinner for an automatic check.
        assert_eq!(flow.port().published(), [UpdateState::Available { info: info("1.0.1") }]);
    }

    #[test]
    fn a_failed_automatic_check_is_silent() {
        let flow = Flow::new(Script::new(CheckResult::Failed("offline".into())));
        run(flow.check(false));
        assert_eq!(flow.state(), UpdateState::Idle);
        assert!(flow.port().published().is_empty());
    }

    #[test]
    fn a_failed_manual_check_shows_the_error() {
        let flow = Flow::new(Script::new(CheckResult::Failed("offline".into())));
        run(flow.check(true));
        assert_eq!(
            flow.port().published(),
            [UpdateState::Checking, UpdateState::Error { message: "offline".into(), info: None }]
        );
    }

    #[test]
    fn a_manual_check_with_nothing_new_says_up_to_date() {
        let flow = Flow::new(Script::new(CheckResult::NoUpdate { current: "1.0.0".into() }));
        run(flow.check(true));
        assert_eq!(flow.state(), UpdateState::UpToDate { version: "1.0.0".into() });
    }

    #[test]
    fn update_now_downloads_with_progress_then_installs_when_idle() {
        let flow = Flow::new(Script::new(found()));
        run(flow.check(false));
        assert_eq!(run(flow.update_now()), InstallOutcome::Started);
        assert_eq!(flow.port().calls(), ["check", "download", "install 1.0.1"]);
        let progress: Vec<u64> = flow
            .port()
            .published()
            .iter()
            .filter_map(|s| match s {
                UpdateState::Downloading { downloaded, total, .. } => {
                    assert_eq!(*total, Some(300), "the manifest's size stands in");
                    Some(*downloaded)
                }
                _ => None,
            })
            .collect();
        assert_eq!(progress, [0, 100, 200, 300]);
        assert_eq!(flow.state(), UpdateState::Installing { info: info("1.0.1") });
    }

    #[test]
    fn nothing_is_downloaded_without_an_available_update() {
        let flow = Flow::new(Script::new(found()));
        assert_eq!(run(flow.update_now()), InstallOutcome::Nothing);
        assert!(flow.port().calls().is_empty());
    }

    #[test]
    fn a_busy_app_waits_and_installs_at_the_next_safe_moment() {
        let script = Script::new(found());
        *lock(&script.busy) = vec![Some(Busy::Recording), Some(Busy::Exporting), None];
        let flow = Flow::new(script);
        run(flow.check(false));
        assert_eq!(run(flow.update_now()), InstallOutcome::Waiting(Busy::Recording));
        match flow.state() {
            UpdateState::Waiting { reason, message, .. } => {
                assert_eq!(reason, Busy::Recording);
                assert_eq!(message, "Will install when recording stops");
            }
            other => panic!("expected waiting, got {other:?}"),
        }
        // No check while waiting.
        assert!(!run(flow.check(false)));
        assert_eq!(flow.try_install(), InstallOutcome::Waiting(Busy::Exporting));
        assert_eq!(flow.try_install(), InstallOutcome::Started);
        assert_eq!(flow.port().calls(), ["check", "download", "install 1.0.1"]);
    }

    #[test]
    fn a_press_while_waiting_tries_the_install_again() {
        let script = Script::new(found());
        *lock(&script.busy) = vec![Some(Busy::Saving), None];
        let flow = Flow::new(script);
        run(flow.check(false));
        assert_eq!(run(flow.update_now()), InstallOutcome::Waiting(Busy::Saving));
        assert_eq!(run(flow.update_now()), InstallOutcome::Started);
        // Downloaded once.
        assert_eq!(flow.port().calls(), ["check", "download", "install 1.0.1"]);
    }

    #[test]
    fn a_failed_download_can_be_retried() {
        let mut script = Script::new(found());
        script.download_fails = Some("signature".into());
        let flow = Flow::new(script);
        run(flow.check(false));
        assert_eq!(run(flow.update_now()), InstallOutcome::DownloadFailed);
        assert_eq!(
            flow.state(),
            UpdateState::Error { message: "signature".into(), info: Some(info("1.0.1")) }
        );
        assert_eq!(run(flow.update_now()), InstallOutcome::DownloadFailed);
        assert_eq!(flow.port().calls(), ["check", "download", "download"]);
    }

    #[test]
    fn a_failed_install_shows_its_error() {
        let mut script = Script::new(found());
        script.install_fails = Some("access denied".into());
        let flow = Flow::new(script);
        run(flow.check(false));
        assert_eq!(run(flow.update_now()), InstallOutcome::InstallFailed);
        assert_eq!(
            flow.state(),
            UpdateState::Error { message: "access denied".into(), info: Some(info("1.0.1")) }
        );
    }

    #[test]
    fn an_automatic_check_never_overwrites_a_download_started_meanwhile() {
        let flow = Flow::new(Script::new(found()));
        run(flow.check(false));
        // A check's result lands only on the state it started from.
        assert!(!flow.replace_if(&UpdateState::Idle, UpdateState::Idle));
        let downloading = UpdateState::Downloading { info: info("1.0.1"), downloaded: 0, total: None };
        flow.set(downloading.clone());
        assert!(!run(flow.check(false)), "no check while downloading");
        assert_eq!(flow.state(), downloading);
    }
}
