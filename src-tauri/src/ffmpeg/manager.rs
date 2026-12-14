//! The FFmpeg manager: finds FFmpeg at start-up, downloads and installs the standard build,
//! switches to the user's own file, and hands out the path to everything that runs FFmpeg.
//!
//! The app side (events, settings, the recorder, what counts as busy) is behind [`Host`], so
//! the flow is tested with a fake host and a local HTTP server.
//!
//! Replacing FFmpeg waits for a moment when nothing uses it (the gate): no recording, save,
//! export or folder move, and no other FFmpeg run holding a [`Lease`]. A running `ffmpeg.exe`
//! cannot be replaced on Windows anyway, and stopping a recording to swap it would lose the
//! player's buffer; waiting costs nothing but time.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use super::archive::{self, ArchiveError};
use super::capability::{CapabilityError, Capabilities};
use super::fetch::{Cancel, FetchError, Fetcher, Limits};
use super::machine::{plain_failure, Busy, Facts, FfmpegInfo, FfmpegStatus, Machine, Meter, Step};
use super::source::{self, Pin, Sources};
use super::store::{self, Kind, Sidecar, Store};
use crate::applog;
use crate::error::{AppError, Result};

/// The message of [`AppError::FfmpegMissing`].
pub const MISSING_MESSAGE: &str =
    "FFmpeg is needed for this. Download it from the banner at the top of Overworld's window.";

/// The app side of the manager.
pub trait Host: Send + Sync + 'static {
    /// The status changed (emit it to the UI).
    fn publish(&self, status: &FfmpegStatus);
    /// What keeps FFmpeg from being replaced now, apart from leases.
    fn busy(&self) -> Option<Busy>;
    /// Runs the capability check (blocking).
    fn check(&self, exe: &Path) -> std::result::Result<Capabilities, CapabilityError>;
    /// Stores the user's own file in the settings (`None` = use the standard download).
    fn save_custom_path(&self, path: Option<&Path>) -> Result<()>;
    /// `info` is now the FFmpeg to use (record, probe the encoders). `fresh` when it became
    /// available during this run after none was (make the thumbnails and durations that
    /// could not be made meanwhile).
    fn available(&self, info: &FfmpegInfo, fresh: bool);
    /// A downloaded build is about to replace the managed `ffmpeg.exe` (nothing that keeps
    /// FFmpeg busy runs, see [`Host::busy`]): what still runs the file in use lets go of it
    /// (desktop capture, which does not count as busy). Followed by [`Host::available`],
    /// or by [`Host::replace_abandoned`] if the replacement fails. Blocking.
    fn release_for_replace(&self);
    /// The replacement announced by [`Host::release_for_replace`] did not happen: what let
    /// go of FFmpeg takes it up again.
    fn replace_abandoned(&self);
}

/// Holds FFmpeg "in use" while alive: a replacement waits for it.
pub struct Lease {
    pub path: PathBuf,
    count: Arc<AtomicUsize>,
}

impl Drop for Lease {
    fn drop(&mut self) {
        self.count.fetch_sub(1, Ordering::SeqCst);
    }
}

/// How often a waiting install looks for its moment.
const GATE_POLL: Duration = Duration::from_millis(500);

pub struct Manager<H: Host> {
    pub store: Store,
    sources: Sources,
    limits: Limits,
    host: H,
    machine: Mutex<Machine>,
    leases: Arc<AtomicUsize>,
    cancel: Mutex<Option<Cancel>>,
    /// The address whose partial download in `store.part()` a Retry may continue.
    resumable: Mutex<Option<String>>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|p| p.into_inner())
}

/// The outcome of a failed run: the message and what a build lacked.
struct Failure {
    message: String,
    missing: Vec<String>,
}

impl Failure {
    fn plain(message: String) -> Self {
        Failure { message, missing: Vec::new() }
    }
}

impl<H: Host> Manager<H> {
    pub fn new(store: Store, sources: Sources, limits: Limits, host: H) -> Self {
        let facts = Facts {
            download_url: sources.pinned.url.clone(),
            download_bytes: source::PINNED_ZIP_SIZE,
            publisher_url: source::PUBLISHER_URL.into(),
            site_url: source::FFMPEG_SITE_URL.into(),
        };
        Manager {
            store,
            sources,
            limits,
            host,
            machine: Mutex::new(Machine::new(facts)),
            leases: Arc::new(AtomicUsize::new(0)),
            cancel: Mutex::new(None),
            resumable: Mutex::new(None),
        }
    }

    pub fn host(&self) -> &H {
        &self.host
    }

    pub fn status(&self) -> FfmpegStatus {
        lock(&self.machine).status.clone()
    }

    fn change(&self, f: impl FnOnce(&mut Machine)) {
        let status = {
            let mut m = lock(&self.machine);
            f(&mut m);
            m.status.clone()
        };
        self.host.publish(&status);
    }

    /// The FFmpeg to run now, if any.
    pub fn current_path(&self) -> Option<PathBuf> {
        lock(&self.machine).status.current.as_ref().map(|c| c.path.clone())
    }

    /// The FFmpeg to run, held in use until the lease drops; [`AppError::FfmpegMissing`]
    /// while there is none.
    pub fn acquire(&self) -> Result<Lease> {
        // Counted before the path is read: an install that sees no lease cannot have a
        // reader that is about to start the old file.
        self.leases.fetch_add(1, Ordering::SeqCst);
        let count = self.leases.clone();
        match self.current_path() {
            Some(path) => Ok(Lease { path, count }),
            None => {
                count.fetch_sub(1, Ordering::SeqCst);
                Err(AppError::FfmpegMissing(MISSING_MESSAGE.into()))
            }
        }
    }

    /// What keeps FFmpeg from being replaced now.
    pub fn gate(&self) -> Option<Busy> {
        self.host.busy().or_else(|| (self.leases.load(Ordering::SeqCst) > 0).then_some(Busy::InUse))
    }

    // ---- start-up ----

    /// Finds FFmpeg: the user's own file if one is set (and passes the check), else the
    /// managed download. Deletes what an interrupted download left. Blocking.
    pub fn resolve(&self, custom: Option<&Path>, dev: Option<&Path>) {
        let removed = self.store.remove_temps();
        if removed > 0 {
            applog::info(&format!("deleted {removed} leftover FFmpeg download file(s)"));
        }
        let (current, notice) = self.find(custom, dev);
        match &current {
            Some(info) => applog::info(&format!(
                "FFmpeg {} ({}): {}",
                info.version,
                if info.kind == Kind::Custom { "your own file" } else { "standard download" },
                info.path.display()
            )),
            None => applog::warn(&format!(
                "FFmpeg is not available{}; recording and editing are off until it is",
                notice.as_deref().map(|n| format!(" ({n})")).unwrap_or_default()
            )),
        }
        let found = current.clone();
        self.change(|m| m.resolved(current, notice));
        if let Some(info) = found {
            self.host.available(&info, false);
        }
    }

    fn find(&self, custom: Option<&Path>, dev: Option<&Path>) -> (Option<FfmpegInfo>, Option<String>) {
        // Only a full path counts (the settings load drops others too).
        if let Some(path) = custom.filter(|p| p.is_absolute()) {
            return match self.host.check(path) {
                Ok(caps) => (Some(custom_info(path, &caps)), None),
                Err(e) => (None, Some(custom_failed_notice(path, &e))),
            };
        }
        if let Some(path) = dev {
            if let Ok(caps) = self.host.check(path) {
                return (Some(custom_info(path, &caps)), None);
            }
        }
        let exe = self.store.exe();
        if !exe.is_file() {
            return (None, None);
        }
        match self.host.check(&exe) {
            Ok(caps) => {
                let info = match self.store.load_sidecar() {
                    Some(sidecar) => FfmpegInfo { version: caps.version, ..FfmpegInfo::from_sidecar(exe, &sidecar) },
                    None => FfmpegInfo {
                        path: exe,
                        version: caps.version,
                        kind: Kind::Managed,
                        source_url: None,
                        sha256: None,
                        date: None,
                        tested: false,
                    },
                };
                // The untested fallback build keeps its note; a file without a sidecar has
                // no known source and gets none.
                let notice = (!info.tested && info.source_url.is_some())
                    .then(|| super::machine::UNTESTED_NOTICE.to_string());
                (Some(info), notice)
            }
            Err(e) => {
                applog::warn(&format!("the downloaded FFmpeg failed its check: {e}"));
                (
                    None,
                    Some(format!(
                        "The downloaded FFmpeg did not pass its check ({e}). Download it again."
                    )),
                )
            }
        }
    }

    /// The existing-install offer: true once (when FFmpeg is missing after setup and no
    /// download was ever started here), and then the download starts.
    pub fn take_offer(&self, setup_complete: bool) -> bool {
        let missing = {
            let m = lock(&self.machine);
            m.status.current.is_none() && !m.status.job.running() && m.status.job != super::machine::Job::Checking
        };
        if !setup_complete || !missing || self.store.offered_marker().exists() {
            return false;
        }
        self.mark_offered();
        true
    }

    fn mark_offered(&self) {
        let _ = self.store.ensure_dir().and_then(|()| std::fs::write(self.store.offered_marker(), b""));
    }

    // ---- download ----

    /// Starts a download of the standard build (also Retry). Refused while one runs.
    pub fn begin_download(&self) -> Result<Cancel> {
        let mut m = lock(&self.machine);
        m.begin().map_err(|e| AppError::InvalidInput(e.into()))?;
        let status = m.status.clone();
        drop(m);
        self.host.publish(&status);
        self.mark_offered();
        let cancel = Cancel::default();
        *lock(&self.cancel) = Some(cancel.clone());
        Ok(cancel)
    }

    /// The Cancel button: stops a running download, check or wait.
    pub fn cancel(&self) {
        if let Some(c) = lock(&self.cancel).as_ref() {
            c.cancel();
        }
    }

    /// Runs the download started by [`Manager::begin_download`] to its end.
    pub async fn run_download(&self, cancel: Cancel) {
        let outcome = self.download(&cancel).await;
        let _ = std::fs::remove_file(self.store.new_exe());
        if !lock(&self.resumable).is_some() {
            let _ = std::fs::remove_file(self.store.part());
        }
        *lock(&self.cancel) = None;
        match outcome {
            Ok(info) => {
                let was_missing = self.current_path().is_none();
                if info.tested {
                    applog::info(&format!("FFmpeg {} installed at {}", info.version, info.path.display()));
                } else {
                    applog::warn(&format!(
                        "FFmpeg {} installed at {}: an UNTESTED build (the publisher's newest of the series, from {})",
                        info.version,
                        info.path.display(),
                        info.source_url.as_deref().unwrap_or("?")
                    ));
                }
                self.change(|m| m.installed(info.clone()));
                self.host.available(&info, was_missing);
            }
            Err(_) if cancel.is_cancelled() => {
                applog::info("FFmpeg download cancelled");
                *lock(&self.resumable) = None;
                let _ = std::fs::remove_file(self.store.part());
                self.change(Machine::cancelled);
            }
            Err(f) => {
                applog::warn(&format!("FFmpeg download failed: {}{}", f.message, if f.missing.is_empty() { String::new() } else { format!(" (missing: {})", f.missing.join(", ")) }));
                self.change(|m| m.failed(f.message, f.missing));
            }
        }
    }

    async fn download(&self, cancel: &Cancel) -> std::result::Result<FfmpegInfo, Failure> {
        self.store.ensure_dir().map_err(|e| Failure::plain(format!("The FFmpeg folder could not be created ({e}).")))?;
        if let Some(free) = store::free_space(&self.store.dir) {
            if let Some(message) = store::space_message(free, store::space_needed(source::PINNED_ZIP_SIZE)) {
                return Err(Failure::plain(message));
            }
        }
        let fetcher = Fetcher::new(self.sources.allow_loopback, self.limits)
            .map_err(|e| Failure::plain(plain_failure("FFmpeg could not be downloaded", &e.to_string())))?;
        let pinned = self.sources.pinned.clone();
        applog::info(&format!("downloading FFmpeg from {}", pinned.url));
        let (pin, tested) = match self.fetch(&fetcher, &pinned.url, false, cancel).await {
            Ok(()) => (pinned, !self.sources.overridden()),
            Err(FetchError::Gone(code)) => {
                applog::warn(&format!(
                    "the pinned FFmpeg build is gone (HTTP {code}); trying the publisher's newest build of the same series"
                ));
                let pin = self.fallback_pin(&fetcher, cancel).await?;
                self.fetch(&fetcher, &pin.url, true, cancel).await.map_err(|e| self.fetch_failure(&e))?;
                (pin, false)
            }
            Err(e) => return Err(self.fetch_failure(&e)),
        };
        self.verify_and_extract(&pin, cancel).await?;
        self.change(|m| m.step(Step::Check));
        let new_exe = self.store.new_exe();
        let caps = self.check_blocking(&new_exe).await.map_err(|e| check_failure("The downloaded FFmpeg", e))?;
        if cancel.is_cancelled() {
            return Err(Failure::plain("cancelled".into()));
        }
        self.wait_for_gate(cancel).await?;
        let sidecar = Sidecar {
            kind: Kind::Managed,
            source_url: Some(pin.url.clone()),
            version: caps.version,
            sha256: store::sha256_file(&new_exe).ok(),
            date: chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
            tested,
        };
        // Nothing awaits from here to the rename: a cancel cannot leave FFmpeg let go of.
        tokio::task::block_in_place(|| self.host.release_for_replace());
        self.store.install(&sidecar).map_err(|e| {
            self.host.replace_abandoned();
            Failure::plain(format!("FFmpeg was downloaded but could not be put in place ({e}). Press Retry."))
        })?;
        // The standard build replaces the user's own file, if one was set.
        if let Err(e) = self.host.save_custom_path(None) {
            applog::warn(&format!("could not clear the custom FFmpeg setting: {e}"));
        }
        Ok(FfmpegInfo::from_sidecar(self.store.exe(), &sidecar))
    }

    /// Downloads `url` into the part file with progress; keeps it for a Retry after a
    /// network failure (resuming only the same address).
    async fn fetch(&self, fetcher: &Fetcher, url: &str, fallback: bool, cancel: &Cancel) -> std::result::Result<(), FetchError> {
        let part = self.store.part();
        let resume = lock(&self.resumable).take().is_some_and(|u| u == url) && part.is_file();
        if !resume {
            let _ = std::fs::remove_file(&part);
        }
        let started = Instant::now();
        let meter = Mutex::new(Meter::default());
        let last = Mutex::new(Instant::now() - Duration::from_secs(1));
        let result = fetcher
            .to_file(url, &part, resume, cancel, |done, total| {
                let rate = lock(&meter).sample(started.elapsed(), done);
                let mut last = lock(&last);
                // At most ~8 updates a second, and always the last one.
                if last.elapsed() >= Duration::from_millis(120) || total == Some(done) {
                    *last = Instant::now();
                    self.change(|m| m.progress(done, total, rate, fallback));
                }
            })
            .await;
        if let Err(e) = &result {
            if e.resumable() {
                *lock(&self.resumable) = Some(url.to_string());
            }
        }
        result.map(|_| ())
    }

    fn fetch_failure(&self, e: &FetchError) -> Failure {
        Failure::plain(match e {
            FetchError::Stalled => "The FFmpeg download stalled: nothing arrived for a while. Check your internet \
                 connection and press Retry (it continues where it stopped)."
                .into(),
            FetchError::Network(_) => plain_failure("Could not reach GitHub to download FFmpeg", &e.to_string()),
            _ => plain_failure("FFmpeg could not be downloaded", &e.to_string()),
        })
    }

    /// The fallback's address and the publisher's checksum for it.
    async fn fallback_pin(&self, fetcher: &Fetcher, cancel: &Cancel) -> std::result::Result<Pin, Failure> {
        let asset = source::file_name_of(&self.sources.fallback_url).unwrap_or_default();
        let checksums = fetcher.text(&self.sources.checksums_url, cancel).await.map_err(|e| {
            Failure::plain(plain_failure(
                "The FFmpeg build Overworld was tested with is no longer published, and the publisher's checksum \
                 file for the newest build could not be read",
                &e.to_string(),
            ))
        })?;
        let hash = source::checksum_for(&checksums, &asset).ok_or_else(|| {
            Failure::plain(format!(
                "The FFmpeg build Overworld was tested with is no longer published, and the publisher's checksum \
                 file does not list {asset}, so nothing was downloaded. Use your own ffmpeg.exe, or update Overworld."
            ))
        })?;
        Ok(Pin { url: self.sources.fallback_url.clone(), zip_sha256: hash, exe_sha256: None })
    }

    async fn verify_and_extract(&self, pin: &Pin, cancel: &Cancel) -> std::result::Result<(), Failure> {
        self.change(|m| m.step(Step::Hash));
        let part = self.store.part();
        let hash = blocking(move || store::sha256_file(&part)).await
            .map_err(|e| Failure::plain(format!("The downloaded file could not be read ({e}). Press Retry.")))?;
        if !store::hash_matches(&hash, &pin.zip_sha256) {
            applog::warn(&format!("FFmpeg archive SHA-256 {hash} does not match {}", pin.zip_sha256));
            return Err(Failure::plain(
                "The downloaded FFmpeg archive did not match its published checksum, so it was not used. \
                 Press Retry to download it again."
                    .into(),
            ));
        }
        if cancel.is_cancelled() {
            return Err(Failure::plain("cancelled".into()));
        }
        self.change(|m| m.step(Step::Extract));
        let (part, new_exe) = (self.store.part(), self.store.new_exe());
        let extracted = blocking(move || Ok(archive::extract_ffmpeg(&part, &new_exe, archive::MAX_EXE_BYTES))).await;
        match extracted {
            Ok(Ok(_)) => {}
            Ok(Err(e)) => return Err(Failure::plain(archive_failure(&e))),
            Err(e) => return Err(Failure::plain(format!("ffmpeg.exe could not be extracted ({e})."))),
        }
        if let Some(expected) = &pin.exe_sha256 {
            let new_exe = self.store.new_exe();
            let hash = blocking(move || store::sha256_file(&new_exe)).await.unwrap_or_default();
            if !store::hash_matches(&hash, expected) {
                return Err(Failure::plain(
                    "ffmpeg.exe in the download did not match the build Overworld was tested with, so it was not used."
                        .into(),
                ));
            }
        }
        Ok(())
    }

    async fn check_blocking(&self, exe: &Path) -> std::result::Result<Capabilities, CapabilityError> {
        // A blocking run of up to a few minutes on this worker thread (the runtime is
        // multi-threaded); the host is borrowed from `self`, so it cannot move to
        // `spawn_blocking`.
        tokio::task::block_in_place(|| self.host.check(exe))
    }

    /// Waits until nothing uses FFmpeg (see the module comment), showing why.
    async fn wait_for_gate(&self, cancel: &Cancel) -> std::result::Result<(), Failure> {
        let mut told = None;
        loop {
            let Some(reason) = self.gate() else { return Ok(()) };
            if told != Some(reason) {
                told = Some(reason);
                applog::info(&format!("FFmpeg is ready to install; waiting: {}", reason.message()));
                self.change(|m| m.waiting(reason));
            }
            tokio::select! {
                _ = tokio::time::sleep(GATE_POLL) => {}
                _ = cancel.cancelled() => return Err(Failure::plain("cancelled".into())),
            }
        }
    }

    // ---- the user's own file ----

    /// Uses `path` (an `ffmpeg.exe` the user picked) in place, after the capability check.
    /// Refused while FFmpeg is in use or a download runs. Blocking.
    pub fn use_custom(&self, path: &Path) -> Result<FfmpegStatus> {
        if !path.is_absolute() {
            return Err(AppError::InvalidInput(format!(
                "{} is not a full path to an ffmpeg.exe",
                path.display()
            )));
        }
        if lock(&self.machine).status.job.running() {
            return Err(AppError::InvalidInput(
                "FFmpeg is being downloaded. Cancel the download first.".into(),
            ));
        }
        if let Some(reason) = self.gate() {
            return Err(AppError::InvalidInput(format!("Not now: {}", busy_now(reason))));
        }
        let caps = self.host.check(path).map_err(|e| AppError::Ffmpeg(custom_check_message(path, &e)))?;
        self.host.save_custom_path(Some(path))?;
        let info = custom_info(path, &caps);
        let was_missing = self.current_path().is_none();
        applog::info(&format!("using your own FFmpeg {}: {}", info.version, path.display()));
        self.change(|m| m.switched(info.clone()));
        self.host.available(&info, was_missing);
        Ok(self.status())
    }

    /// Back to the standard build: uses the downloaded one if it is there and passes the
    /// check, else downloads it (returns the cancel switch of that download).
    pub fn use_managed(&self) -> Result<Option<Cancel>> {
        if lock(&self.machine).status.job.running() {
            return Err(AppError::InvalidInput(super::machine::ALREADY_RUNNING.into()));
        }
        if let Some(reason) = self.gate() {
            return Err(AppError::InvalidInput(format!("Not now: {}", busy_now(reason))));
        }
        let exe = self.store.exe();
        if let (Some(sidecar), Ok(caps)) = (self.store.load_sidecar(), self.host.check(&exe)) {
            self.host.save_custom_path(None)?;
            let info = FfmpegInfo { version: caps.version, ..FfmpegInfo::from_sidecar(exe.clone(), &sidecar) };
            let was_missing = self.current_path().is_none();
            self.change(|m| m.installed(info.clone()));
            self.host.available(&info, was_missing);
            return Ok(None);
        }
        self.begin_download().map(Some)
    }
}

/// The reason as a sentence for an action refused now.
fn busy_now(reason: Busy) -> &'static str {
    match reason {
        Busy::Recording => "a game is being recorded. Try again when it closes.",
        Busy::Saving => "a clip is being saved. Try again in a moment.",
        Busy::Exporting => "an edit is being exported. Try again when it finishes.",
        Busy::Moving => "the clips folder is being moved. Try again when it finishes.",
        Busy::InUse => "FFmpeg is busy. Try again in a moment.",
    }
}

fn custom_info(path: &Path, caps: &Capabilities) -> FfmpegInfo {
    FfmpegInfo {
        path: path.to_path_buf(),
        version: caps.version.clone(),
        kind: Kind::Custom,
        source_url: None,
        sha256: None,
        date: None,
        tested: false,
    }
}

fn custom_failed_notice(path: &Path, e: &CapabilityError) -> String {
    if !path.is_file() {
        format!(
            "Your own FFmpeg ({}) was not found, so recording and editing are off. Download the standard build \
             or choose another ffmpeg.exe.",
            path.display()
        )
    } else {
        format!(
            "Your own FFmpeg ({}) did not pass its check: {e}. Recording and editing are off. Download the \
             standard build or choose another ffmpeg.exe.",
            path.display()
        )
    }
}

fn custom_check_message(path: &Path, e: &CapabilityError) -> String {
    format!("{} cannot be used: {e}.", path.display())
}

fn check_failure(what: &str, e: CapabilityError) -> Failure {
    match e {
        CapabilityError::Missing(missing) => Failure {
            message: format!("{what} lacks parts Overworld needs, so it was not installed."),
            missing,
        },
        CapabilityError::NotFfmpeg(why) => Failure::plain(format!("{what} did not run ({why}), so it was not installed.")),
    }
}

fn archive_failure(e: &ArchiveError) -> String {
    format!("The downloaded FFmpeg archive could not be used: {e}.")
}

async fn blocking<T: Send + 'static>(f: impl FnOnce() -> std::io::Result<T> + Send + 'static) -> std::io::Result<T> {
    tokio::task::spawn_blocking(f).await.map_err(std::io::Error::other)?
}

#[cfg(test)]
#[path = "manager_tests.rs"]
mod tests;
