//! The update button's states and the pure rules between them: what a check result does to
//! the state (a failed automatic check changes nothing), when a check may run, what may be
//! downloaded, what blocks an install, version comparison, and the download progress
//! throttle. No I/O here; `flow.rs` drives it and `mod.rs` connects it to the plugin.

use serde::Serialize;

/// An update found by a check, as the UI shows it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateInfo {
    /// The new version (`1.0.1`).
    pub version: String,
    /// The running version.
    pub current_version: String,
    /// The release notes from the manifest (`notes`, Markdown), if any.
    pub notes: Option<String>,
    /// The release date (`pub_date`, RFC 3339), if any.
    pub date: Option<String>,
    /// The installer's size in bytes, if the manifest gives it.
    pub size: Option<u64>,
}

/// What keeps an install from starting now: the installer closes the app, so it never runs
/// while a game is being recorded, a clip is being saved, an editor export is running, the
/// clips folder is being moved, or the library is being changed (a mix change or a rescan).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Busy {
    Recording,
    Saving,
    Exporting,
    Moving,
    Library,
}

impl Busy {
    /// The line the button's panel and tooltip show while the install waits.
    pub fn waiting_text(self) -> &'static str {
        match self {
            Busy::Recording => "Will install when recording stops",
            Busy::Saving => "Will install when the clip is saved",
            Busy::Exporting => "Will install when the export finishes",
            Busy::Moving => "Will install when the clips folder move finishes",
            Busy::Library => "Will install when the library finishes updating",
        }
    }
}

/// The first reason found, in this order: recording, saving, exporting, moving, library.
pub fn busy_reason(recording: bool, saving: bool, exporting: bool, moving: bool, library: bool) -> Option<Busy> {
    if recording {
        Some(Busy::Recording)
    } else if saving {
        Some(Busy::Saving)
    } else if exporting {
        Some(Busy::Exporting)
    } else if moving {
        Some(Busy::Moving)
    } else if library {
        Some(Busy::Library)
    } else {
        None
    }
}

/// The update button's state, sent to the UI as `{ state: "...", ... }` (event `update-state`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "state", rename_all = "camelCase")]
pub enum UpdateState {
    /// Nothing known yet (or the last automatic check found nothing new).
    Idle,
    /// A check the user asked for is running (automatic checks run without showing this).
    Checking,
    /// The check the user asked for found no newer version; `version` is the running one.
    UpToDate { version: String },
    /// A newer version exists; nothing is downloaded until the user presses "Update now".
    Available { info: UpdateInfo },
    /// The update is downloading (`total` from the response, else the manifest's size).
    Downloading {
        info: UpdateInfo,
        downloaded: u64,
        total: Option<u64>,
    },
    /// Downloaded and verified; the install waits for `reason` to end.
    Waiting {
        info: UpdateInfo,
        reason: Busy,
        message: String,
    },
    /// The installer is starting; the app closes and restarts in the new version.
    Installing { info: UpdateInfo },
    /// The last step the user asked for failed. With `info`, retrying downloads that update
    /// again; without, retrying checks again.
    Error {
        message: String,
        info: Option<UpdateInfo>,
    },
}

/// What a check returned.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CheckResult {
    Found(UpdateInfo),
    /// No newer version; `current` is the running version.
    NoUpdate { current: String },
    /// Why the check failed, in plain words.
    Failed(String),
}

impl UpdateState {
    /// A check may start: not while one runs, nor while an update downloads, waits or installs.
    pub fn may_check(&self) -> bool {
        matches!(
            self,
            UpdateState::Idle
                | UpdateState::UpToDate { .. }
                | UpdateState::Available { .. }
                | UpdateState::Error { .. }
        )
    }

    /// The update "Update now" (or Retry) would download, if any.
    pub fn downloadable(&self) -> Option<&UpdateInfo> {
        match self {
            UpdateState::Available { info } => Some(info),
            UpdateState::Error { info: Some(info), .. } => Some(info),
            _ => None,
        }
    }

    /// The update this state is about, if any.
    pub fn info(&self) -> Option<&UpdateInfo> {
        match self {
            UpdateState::Available { info }
            | UpdateState::Downloading { info, .. }
            | UpdateState::Waiting { info, .. }
            | UpdateState::Installing { info } => Some(info),
            UpdateState::Error { info, .. } => info.as_ref(),
            _ => None,
        }
    }

    /// The state after a check that started from `before`. A found update always shows. A
    /// check the user asked for reports "up to date" or its error; an automatic one is quiet:
    /// nothing new leaves the state as it was (an update that is no longer offered goes back
    /// to idle), and a failure changes nothing (it is only logged).
    pub fn after_check(before: &UpdateState, manual: bool, result: CheckResult) -> UpdateState {
        match result {
            CheckResult::Found(info) => UpdateState::Available { info },
            CheckResult::NoUpdate { current } if manual => UpdateState::UpToDate { version: current },
            CheckResult::NoUpdate { .. } => match before {
                UpdateState::Available { .. } | UpdateState::Error { .. } | UpdateState::Checking => {
                    UpdateState::Idle
                }
                other => other.clone(),
            },
            CheckResult::Failed(message) if manual => UpdateState::Error { message, info: None },
            CheckResult::Failed(_) => match before {
                UpdateState::Checking => UpdateState::Idle,
                other => other.clone(),
            },
        }
    }
}

/// Whether `remote` is newer than `current` (semantic versions; a leading `v` is ignored).
/// Anything that is not a version is never newer.
pub fn is_newer(remote: &str, current: &str) -> bool {
    match (parse_version(remote), parse_version(current)) {
        (Some(r), Some(c)) => r > c,
        _ => false,
    }
}

/// `1.2.3` / `v1.2.3` as a semantic version.
pub fn parse_version(text: &str) -> Option<semver::Version> {
    semver::Version::parse(text.trim().trim_start_matches('v')).ok()
}

/// Decides which download progress reports reach the UI: about every 1 % (at least every
/// 256 KiB when the size is unknown), and always the last one.
#[derive(Debug, Default)]
pub struct ProgressThrottle {
    downloaded: u64,
    published: u64,
}

impl ProgressThrottle {
    const MIN_STEP: u64 = 256 * 1024;

    /// Adds `chunk` bytes; returns the new total if it should be shown.
    pub fn add(&mut self, chunk: u64, total: Option<u64>) -> Option<u64> {
        self.downloaded += chunk;
        let step = total.map_or(Self::MIN_STEP, |t| (t / 100).max(1));
        let done = total.is_some_and(|t| self.downloaded >= t);
        if done || self.downloaded - self.published >= step {
            self.published = self.downloaded;
            return Some(self.downloaded);
        }
        None
    }

    pub fn downloaded(&self) -> u64 {
        self.downloaded
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn info(version: &str) -> UpdateInfo {
        UpdateInfo {
            version: version.into(),
            current_version: "1.0.0".into(),
            notes: Some("- Faster".into()),
            date: None,
            size: Some(1000),
        }
    }

    #[test]
    fn versions_compare_as_semver() {
        assert!(is_newer("1.0.1", "1.0.0"));
        assert!(is_newer("v1.10.0", "1.9.9"));
        assert!(is_newer("2.0.0", "1.99.99"));
        assert!(is_newer("1.0.0", "1.0.0-rc.1"));
        assert!(!is_newer("1.0.0", "1.0.0"));
        assert!(!is_newer("0.9.0", "1.0.0"));
        assert!(!is_newer("1.0.0-rc.1", "1.0.0"));
        assert!(!is_newer("banana", "1.0.0"));
        assert!(!is_newer("1.0.1", ""));
    }

    #[test]
    fn a_found_update_always_shows() {
        for before in [UpdateState::Idle, UpdateState::Checking, UpdateState::UpToDate { version: "1.0.0".into() }] {
            for manual in [true, false] {
                let after = UpdateState::after_check(&before, manual, CheckResult::Found(info("1.0.1")));
                assert_eq!(after, UpdateState::Available { info: info("1.0.1") });
            }
        }
    }

    #[test]
    fn a_manual_check_reports_up_to_date_or_its_error() {
        let none = CheckResult::NoUpdate { current: "1.0.0".into() };
        assert_eq!(
            UpdateState::after_check(&UpdateState::Checking, true, none),
            UpdateState::UpToDate { version: "1.0.0".into() }
        );
        let failed = CheckResult::Failed("offline".into());
        assert_eq!(
            UpdateState::after_check(&UpdateState::Checking, true, failed),
            UpdateState::Error { message: "offline".into(), info: None }
        );
    }

    #[test]
    fn a_failed_automatic_check_changes_nothing() {
        for before in [
            UpdateState::Idle,
            UpdateState::UpToDate { version: "1.0.0".into() },
            UpdateState::Available { info: info("1.0.1") },
        ] {
            let after = UpdateState::after_check(&before, false, CheckResult::Failed("offline".into()));
            assert_eq!(after, before);
        }
    }

    #[test]
    fn an_automatic_check_with_nothing_new_clears_a_withdrawn_update_only() {
        let none = || CheckResult::NoUpdate { current: "1.0.0".into() };
        assert_eq!(
            UpdateState::after_check(&UpdateState::Available { info: info("1.0.1") }, false, none()),
            UpdateState::Idle
        );
        let up_to_date = UpdateState::UpToDate { version: "1.0.0".into() };
        assert_eq!(UpdateState::after_check(&up_to_date, false, none()), up_to_date);
        assert_eq!(UpdateState::after_check(&UpdateState::Idle, false, none()), UpdateState::Idle);
    }

    #[test]
    fn checks_never_interrupt_a_download_a_wait_or_an_install() {
        let i = info("1.0.1");
        assert!(UpdateState::Idle.may_check());
        assert!(UpdateState::Available { info: i.clone() }.may_check());
        assert!(UpdateState::Error { message: "x".into(), info: None }.may_check());
        assert!(!UpdateState::Checking.may_check());
        assert!(!UpdateState::Downloading { info: i.clone(), downloaded: 0, total: None }.may_check());
        assert!(!UpdateState::Waiting {
            info: i.clone(),
            reason: Busy::Recording,
            message: String::new()
        }
        .may_check());
        assert!(!UpdateState::Installing { info: i }.may_check());
    }

    #[test]
    fn only_an_available_update_or_a_failed_download_can_be_downloaded() {
        let i = info("1.0.1");
        assert_eq!(UpdateState::Available { info: i.clone() }.downloadable(), Some(&i));
        assert_eq!(
            UpdateState::Error { message: "x".into(), info: Some(i.clone()) }.downloadable(),
            Some(&i)
        );
        assert_eq!(UpdateState::Error { message: "x".into(), info: None }.downloadable(), None);
        assert_eq!(UpdateState::Idle.downloadable(), None);
        assert_eq!(UpdateState::Installing { info: i }.downloadable(), None);
    }

    #[test]
    fn the_gate_names_the_first_reason() {
        assert_eq!(busy_reason(false, false, false, false, false), None);
        assert_eq!(busy_reason(true, true, true, true, true), Some(Busy::Recording));
        assert_eq!(busy_reason(false, true, true, false, true), Some(Busy::Saving));
        assert_eq!(busy_reason(false, false, true, true, true), Some(Busy::Exporting));
        assert_eq!(busy_reason(false, false, false, true, true), Some(Busy::Moving));
        // A mix change or a library rescan.
        assert_eq!(busy_reason(false, false, false, false, true), Some(Busy::Library));
        assert_eq!(Busy::Library.waiting_text(), "Will install when the library finishes updating");
        assert_eq!(Busy::Recording.waiting_text(), "Will install when recording stops");
    }

    #[test]
    fn progress_is_shown_about_every_percent_and_at_the_end() {
        let mut t = ProgressThrottle::default();
        assert_eq!(t.add(5, Some(1000)), None);
        assert_eq!(t.add(5, Some(1000)), Some(10));
        assert_eq!(t.add(985, Some(1000)), Some(995));
        assert_eq!(t.add(5, Some(1000)), Some(1000));
        let mut unknown = ProgressThrottle::default();
        assert_eq!(unknown.add(100_000, None), None);
        assert_eq!(unknown.add(200_000, None), Some(300_000));
        assert_eq!(unknown.downloaded(), 300_000);
    }

    #[test]
    fn the_state_serialises_with_a_state_tag() {
        let s = UpdateState::Downloading { info: info("1.0.1"), downloaded: 5, total: Some(10) };
        let v = serde_json::to_value(&s).unwrap();
        assert_eq!(v["state"], "downloading");
        assert_eq!(v["info"]["currentVersion"], "1.0.0");
        assert_eq!(v["downloaded"], 5);
        let w = serde_json::to_value(UpdateState::Waiting {
            info: info("1.0.1"),
            reason: Busy::Exporting,
            message: Busy::Exporting.waiting_text().into(),
        })
        .unwrap();
        assert_eq!(w["state"], "waiting");
        assert_eq!(w["reason"], "exporting");
        assert_eq!(serde_json::to_value(UpdateState::UpToDate { version: "1.0.0".into() }).unwrap()["state"], "upToDate");
    }
}
