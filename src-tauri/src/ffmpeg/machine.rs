//! What the UI sees of FFmpeg, and the rules for changing it, without Tauri or the network.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::time::Duration;

use serde::Serialize;

use super::store::{Kind, Sidecar};

/// The FFmpeg in use.
#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct FfmpegInfo {
    pub path: PathBuf,
    /// `ffmpeg -version`.
    pub version: String,
    pub kind: Kind,
    /// Where it was downloaded from (managed only).
    pub source_url: Option<String>,
    pub sha256: Option<String>,
    /// When it was downloaded (managed only), RFC 3339.
    pub date: Option<String>,
    /// The pinned build Overworld was tested with.
    pub tested: bool,
}

impl FfmpegInfo {
    pub fn from_sidecar(path: PathBuf, s: &Sidecar) -> Self {
        FfmpegInfo {
            path,
            version: s.version.clone(),
            kind: s.kind,
            source_url: s.source_url.clone(),
            sha256: s.sha256.clone(),
            date: Some(s.date.clone()),
            tested: s.tested,
        }
    }
}

/// What keeps FFmpeg from being replaced now.
#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum Busy {
    Recording,
    Saving,
    Exporting,
    Moving,
    /// Another FFmpeg run (thumbnail, editor preview, mix change, encoder probe, rescan).
    InUse,
}

impl Busy {
    pub fn message(self) -> &'static str {
        match self {
            Busy::Recording => "FFmpeg is recording a game. It is replaced when the game closes.",
            Busy::Saving => "A clip is being saved. FFmpeg is replaced right after.",
            Busy::Exporting => "An edit is being exported. FFmpeg is replaced when it finishes.",
            Busy::Moving => "The clips folder is being moved. FFmpeg is replaced when it finishes.",
            Busy::InUse => "FFmpeg is busy for a moment. It is replaced when it finishes.",
        }
    }
}

/// The first reason in a fixed order, if any.
pub fn busy_reason(recording: bool, saving: bool, exporting: bool, moving: bool, in_use: bool) -> Option<Busy> {
    [
        (recording, Busy::Recording),
        (saving, Busy::Saving),
        (exporting, Busy::Exporting),
        (moving, Busy::Moving),
        (in_use, Busy::InUse),
    ]
    .into_iter()
    .find_map(|(on, reason)| on.then_some(reason))
}

/// Steps after the download.
#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub enum Step {
    /// Checking the archive's SHA-256.
    Hash,
    /// Taking ffmpeg.exe out of the archive.
    Extract,
    /// Running the capability check.
    Check,
}

/// The download job.
#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(tag = "state", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum Job {
    /// Finding out at start-up whether FFmpeg is there.
    Checking,
    Idle,
    Downloading {
        downloaded: u64,
        total: Option<u64>,
        bytes_per_sec: Option<f64>,
        eta_secs: Option<u64>,
        /// The untested rolling build is being downloaded (the pinned one is gone).
        fallback: bool,
    },
    Verifying { step: Step },
    /// Downloaded and checked, waiting for a moment when FFmpeg is not in use.
    Waiting { reason: Busy, message: String },
    Failed {
        message: String,
        /// What a build lacked (capability check), each as `<kind> <name>`.
        missing: Vec<String>,
    },
}

impl Job {
    /// A job that runs (a second start is refused, Cancel applies).
    pub fn running(&self) -> bool {
        matches!(self, Job::Downloading { .. } | Job::Verifying { .. } | Job::Waiting { .. })
    }
}

/// The addresses and size the UI quotes.
#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Facts {
    pub download_url: String,
    pub download_bytes: u64,
    pub publisher_url: String,
    pub site_url: String,
}

/// Everything the UI shows about FFmpeg (event `ffmpeg-state`, command `ffmpeg_state`).
#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct FfmpegStatus {
    /// The FFmpeg in use; `None` while it is missing (recording and editing are off).
    pub current: Option<FfmpegInfo>,
    pub job: Job,
    /// A lasting note: why a file the user chose is not used, or that an untested build was
    /// downloaded.
    pub notice: Option<String>,
    pub facts: Facts,
}

/// The status and its transitions.
#[derive(Debug, Clone)]
pub struct Machine {
    pub status: FfmpegStatus,
}

/// Why a job could not start.
pub const ALREADY_RUNNING: &str = "FFmpeg is already being downloaded.";

impl Machine {
    pub fn new(facts: Facts) -> Self {
        Machine { status: FfmpegStatus { current: None, job: Job::Checking, notice: None, facts } }
    }

    /// Start-up found `current` (or nothing) with `notice`.
    pub fn resolved(&mut self, current: Option<FfmpegInfo>, notice: Option<String>) {
        self.status.current = current;
        self.status.notice = notice;
        if self.status.job == Job::Checking {
            self.status.job = Job::Idle;
        }
    }

    /// A download starts; refused while one runs or start-up is still checking.
    pub fn begin(&mut self) -> Result<(), &'static str> {
        if self.status.job.running() {
            return Err(ALREADY_RUNNING);
        }
        if self.status.job == Job::Checking {
            return Err("Overworld is still looking for FFmpeg. Try again in a moment.");
        }
        self.status.job = Job::Downloading { downloaded: 0, total: None, bytes_per_sec: None, eta_secs: None, fallback: false };
        Ok(())
    }

    pub fn progress(&mut self, downloaded: u64, total: Option<u64>, rate: Option<f64>, fallback: bool) {
        if !self.status.job.running() {
            return;
        }
        let eta_secs = eta(downloaded, total, rate);
        self.status.job = Job::Downloading { downloaded, total, bytes_per_sec: rate, eta_secs, fallback };
    }

    pub fn step(&mut self, step: Step) {
        if self.status.job.running() {
            self.status.job = Job::Verifying { step };
        }
    }

    pub fn waiting(&mut self, reason: Busy) {
        if self.status.job.running() {
            self.status.job = Job::Waiting { reason, message: reason.message().to_string() };
        }
    }

    /// The new FFmpeg is in place and in use.
    pub fn installed(&mut self, info: FfmpegInfo) {
        self.status.notice = (!info.tested && info.kind == Kind::Managed).then(|| UNTESTED_NOTICE.to_string());
        self.status.current = Some(info);
        self.status.job = Job::Idle;
    }

    /// The user's own file is in use.
    pub fn switched(&mut self, info: FfmpegInfo) {
        self.status.notice = None;
        self.status.current = Some(info);
    }

    pub fn failed(&mut self, message: String, missing: Vec<String>) {
        self.status.job = Job::Failed { message, missing };
    }

    pub fn cancelled(&mut self) {
        self.status.job = Job::Idle;
    }
}

/// The note shown when the fallback build was installed.
pub const UNTESTED_NOTICE: &str = "The FFmpeg build Overworld was tested with is no longer published, so the \
     newest build of the same series was downloaded instead (checked against the publisher's checksum). It \
     has not been tested with this version of Overworld.";

/// Seconds left at `rate` bytes per second.
pub fn eta(downloaded: u64, total: Option<u64>, rate: Option<f64>) -> Option<u64> {
    let (total, rate) = (total?, rate?);
    (rate > 0.0).then(|| (total.saturating_sub(downloaded) as f64 / rate).ceil() as u64)
}

/// Download speed over the last few seconds.
#[derive(Debug, Default)]
pub struct Meter {
    samples: VecDeque<(Duration, u64)>,
}

/// The window the speed is measured over.
pub const METER_WINDOW: Duration = Duration::from_secs(4);

impl Meter {
    /// Records `bytes` downloaded so far at time `now`; returns bytes per second once there
    /// is half a second of history.
    pub fn sample(&mut self, now: Duration, bytes: u64) -> Option<f64> {
        if self.samples.back().is_some_and(|&(_, b)| bytes < b) {
            self.samples.clear(); // started over
        }
        self.samples.push_back((now, bytes));
        while self.samples.len() > 2 && self.samples.front().is_some_and(|&(t, _)| now.saturating_sub(t) > METER_WINDOW) {
            self.samples.pop_front();
        }
        let &(t0, b0) = self.samples.front()?;
        let span = now.saturating_sub(t0).as_secs_f64();
        (span >= 0.5).then(|| (bytes - b0) as f64 / span)
    }
}

/// The plain message for a failed download step.
pub fn plain_failure(what: &str, detail: &str) -> String {
    format!("{what}: {detail}. Press Retry to try again, or use your own ffmpeg.exe.")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn facts() -> Facts {
        Facts { download_url: "u".into(), download_bytes: 1, publisher_url: "p".into(), site_url: "s".into() }
    }

    fn info(kind: Kind, tested: bool) -> FfmpegInfo {
        FfmpegInfo {
            path: PathBuf::from(r"C:\Data\ffmpeg\ffmpeg.exe"),
            version: "n9.1".into(),
            kind,
            source_url: None,
            sha256: None,
            date: None,
            tested,
        }
    }

    #[test]
    fn start_up_then_one_download_at_a_time() {
        let mut m = Machine::new(facts());
        assert_eq!(m.status.job, Job::Checking);
        assert!(m.begin().is_err(), "not while start-up checks");
        m.resolved(None, None);
        assert_eq!(m.status.job, Job::Idle);
        m.begin().unwrap();
        assert_eq!(m.begin(), Err(ALREADY_RUNNING));
        m.progress(50, Some(100), Some(10.0), false);
        assert_eq!(
            m.status.job,
            Job::Downloading { downloaded: 50, total: Some(100), bytes_per_sec: Some(10.0), eta_secs: Some(5), fallback: false }
        );
        m.step(Step::Hash);
        assert_eq!(m.status.job, Job::Verifying { step: Step::Hash });
        m.waiting(Busy::Recording);
        assert!(matches!(&m.status.job, Job::Waiting { reason: Busy::Recording, message } if message.contains("game closes")));
        assert_eq!(m.begin(), Err(ALREADY_RUNNING));
        m.installed(info(Kind::Managed, true));
        assert_eq!(m.status.job, Job::Idle);
        assert!(m.status.current.is_some() && m.status.notice.is_none());
    }

    #[test]
    fn failure_cancel_and_retry() {
        let mut m = Machine::new(facts());
        m.resolved(None, Some("note".into()));
        m.begin().unwrap();
        m.failed("x".into(), vec!["filter zoompan".into()]);
        assert!(!m.status.job.running());
        // Progress after a failure does not bring the job back.
        m.progress(1, None, None, false);
        assert!(matches!(m.status.job, Job::Failed { .. }));
        m.begin().unwrap(); // Retry
        m.cancelled();
        assert_eq!(m.status.job, Job::Idle);
        assert_eq!(m.status.current, None);
    }

    #[test]
    fn the_fallback_build_carries_a_notice_and_a_custom_switch_clears_it() {
        let mut m = Machine::new(facts());
        m.resolved(None, None);
        m.begin().unwrap();
        m.installed(info(Kind::Managed, false));
        assert_eq!(m.status.notice.as_deref(), Some(UNTESTED_NOTICE));
        m.switched(info(Kind::Custom, false));
        assert_eq!(m.status.notice, None);
        assert_eq!(m.status.current.as_ref().unwrap().kind, Kind::Custom);
    }

    #[test]
    fn the_status_serialises_for_the_ui() {
        let mut m = Machine::new(facts());
        m.resolved(None, None);
        m.begin().unwrap();
        m.progress(1, None, None, true);
        let v = serde_json::to_value(&m.status).unwrap();
        assert_eq!(v["job"]["state"], "downloading");
        assert_eq!(v["job"]["bytesPerSec"], serde_json::Value::Null);
        assert_eq!(v["job"]["fallback"], true);
        assert_eq!(v["facts"]["downloadBytes"], 1);
        m.waiting(Busy::InUse);
        assert_eq!(serde_json::to_value(&m.status.job).unwrap()["reason"], "inUse");
        m.installed(info(Kind::Custom, false));
        let v = serde_json::to_value(&m.status).unwrap();
        assert_eq!(v["current"]["kind"], "custom");
        assert_eq!(v["current"]["sourceUrl"], serde_json::Value::Null);
    }

    #[test]
    fn busy_reasons_in_order() {
        assert_eq!(busy_reason(false, false, false, false, false), None);
        assert_eq!(busy_reason(true, true, true, true, true), Some(Busy::Recording));
        assert_eq!(busy_reason(false, true, false, false, true), Some(Busy::Saving));
        assert_eq!(busy_reason(false, false, true, false, false), Some(Busy::Exporting));
        assert_eq!(busy_reason(false, false, false, true, false), Some(Busy::Moving));
        assert_eq!(busy_reason(false, false, false, false, true), Some(Busy::InUse));
    }

    #[test]
    fn speed_and_eta() {
        let mut meter = Meter::default();
        let s = Duration::from_secs;
        assert_eq!(meter.sample(s(0), 0), None);
        assert_eq!(meter.sample(Duration::from_millis(200), 100), None, "too little history");
        assert_eq!(meter.sample(s(1), 1_000_000), Some(1_000_000.0));
        assert_eq!(meter.sample(s(2), 3_000_000), Some(1_500_000.0));
        // Old samples leave the window.
        meter.sample(s(10), 11_000_000);
        assert_eq!(meter.sample(s(11), 12_000_000), Some(1_000_000.0));
        // A restart from zero resets the history.
        assert_eq!(meter.sample(s(12), 10), None);
        assert_eq!(eta(50, Some(150), Some(25.0)), Some(4));
        assert_eq!(eta(50, None, Some(25.0)), None);
        assert_eq!(eta(50, Some(150), Some(0.0)), None);
    }
}
