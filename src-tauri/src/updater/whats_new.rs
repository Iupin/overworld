//! "What's new in X", shown once per version after an update.
//!
//! The record lives in `whats-new.json` in the app's data folder:
//! - `notes`: the release notes of one version. Written right before an update installs
//!   (from the manifest's `notes`), so they show after the restart even offline; else fetched
//!   from the GitHub release `v<version>` on the first start of that version.
//! - `acknowledged`: the last version whose notes were shown and dismissed. Written
//!   atomically (temporary file, then rename), so they show exactly once.
//! - `fetchAttempts`: failed fetches for the running version; after [`MAX_FETCH_ATTEMPTS`]
//!   starts it stops trying.
//!
//! Nothing shows before setup is complete (a fresh install), nor for a version older than one
//! already acknowledged.

use std::fs;
use std::io;
use std::path::Path;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use super::machine::{is_newer, parse_version};

pub const FILE_NAME: &str = "whats-new.json";
/// Starts that may try to fetch a version's notes before it gives up.
pub const MAX_FETCH_ATTEMPTS: u32 = 3;
/// The repository whose releases hold the notes.
pub const REPOSITORY: &str = "Iupin/overworld";
const FETCH_TIMEOUT: Duration = Duration::from_secs(8);
/// A generic client name (GitHub's API refuses requests without one).
pub const USER_AGENT: &str = "Overworld-Updater";

/// One version's release notes (Markdown).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Notes {
    pub version: String,
    pub notes: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Attempts {
    pub version: String,
    pub count: u32,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Record {
    pub acknowledged: Option<String>,
    pub notes: Option<Notes>,
    pub fetch_attempts: Option<Attempts>,
}

/// What the first screen of this start should do about "What's new".
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Startup {
    Nothing,
    /// Show these notes (stored, so available offline).
    Show(Notes),
    /// No notes are stored for this version: fetch them from the release.
    Fetch,
}

impl Record {
    /// What to do at start-up of `current`.
    pub fn startup(&self, current: &str, setup_complete: bool) -> Startup {
        if !setup_complete || parse_version(current).is_none() {
            return Startup::Nothing;
        }
        if let Some(ack) = &self.acknowledged {
            if !is_newer(current, ack) {
                // Shown already (or an older version than one acknowledged).
                return Startup::Nothing;
            }
        }
        match &self.notes {
            Some(notes) if same_version(&notes.version, current) && !notes.notes.trim().is_empty() => {
                Startup::Show(notes.clone())
            }
            _ if self.attempts_for(current) >= MAX_FETCH_ATTEMPTS => Startup::Nothing,
            _ => Startup::Fetch,
        }
    }

    /// Whether the window should open even when the app started in the tray: right after an
    /// update to `current` whose notes are waiting to be shown.
    pub fn just_updated_to(&self, current: &str) -> bool {
        matches!(self.startup(current, true), Startup::Show(_))
    }

    fn attempts_for(&self, version: &str) -> u32 {
        self.fetch_attempts
            .as_ref()
            .filter(|a| same_version(&a.version, version))
            .map_or(0, |a| a.count)
    }

    /// The notes of the update about to install.
    pub fn remember(&mut self, notes: Notes) {
        self.notes = Some(notes);
    }

    /// A fetch for `version` failed.
    pub fn fetch_failed(&mut self, version: &str) {
        let count = self.attempts_for(version) + 1;
        self.fetch_attempts = Some(Attempts { version: version.to_string(), count });
    }

    /// `version`'s notes were shown and dismissed. Never moves backwards.
    pub fn acknowledge(&mut self, version: &str) {
        let newer = self.acknowledged.as_deref().is_none_or(|ack| is_newer(version, ack));
        if newer {
            self.acknowledged = Some(version.to_string());
        }
        self.fetch_attempts = None;
    }

    /// First-run setup finished on `current`: a fresh install has nothing new to tell, so
    /// `current` counts as seen (only if nothing was acknowledged yet). Its notes still show
    /// from About.
    pub fn setup_completed(&mut self, current: &str) {
        if self.acknowledged.is_none() {
            self.acknowledged = Some(current.to_string());
        }
    }

    /// The stored notes of `version`, if any.
    pub fn notes_for(&self, version: &str) -> Option<&Notes> {
        self.notes
            .as_ref()
            .filter(|n| same_version(&n.version, version) && !n.notes.trim().is_empty())
    }
}

fn same_version(a: &str, b: &str) -> bool {
    match (parse_version(a), parse_version(b)) {
        (Some(a), Some(b)) => a == b,
        _ => a == b,
    }
}

/// The record in `path`; an empty one if there is none or it cannot be read.
pub fn load(path: &Path) -> Record {
    fs::read(path)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

/// Writes the record atomically: a temporary file beside it, flushed to disk, then a rename
/// over it (a power loss leaves the old record or the new one, never an empty file). Callers
/// hold the record lock (`Updates::record`).
pub fn save(path: &Path, record: &Record) -> io::Result<()> {
    use std::io::Write as _;
    let json = serde_json::to_vec_pretty(record).map_err(io::Error::other)?;
    let tmp = path.with_extension("json.tmp");
    let written = (|| {
        let mut file = fs::File::create(&tmp)?;
        file.write_all(&json)?;
        file.sync_all()
    })();
    written
        .and_then(|()| fs::rename(&tmp, path))
        .inspect_err(|_| {
            let _ = fs::remove_file(&tmp);
        })
}

/// The GitHub API address of release `v<version>` (anonymous, public).
pub fn release_api_url(api_base: &str, version: &str) -> String {
    format!(
        "{}/repos/{REPOSITORY}/releases/tags/v{}",
        api_base.trim_end_matches('/'),
        version.trim_start_matches('v')
    )
}

/// The release's notes (`body`) from a GitHub release response, if not empty.
pub fn release_body(json: &serde_json::Value) -> Option<String> {
    json.get("body")?
        .as_str()
        .map(|b| b.replace("\r\n", "\n"))
        .filter(|b| !b.trim().is_empty())
}

/// Fetches the notes of release `v<version>`: a plain anonymous GET with a generic client
/// name and a short timeout.
pub async fn fetch_notes(api_base: &str, version: &str) -> Result<String, String> {
    let url = release_api_url(api_base, version);
    let client = reqwest::Client::builder()
        .user_agent(USER_AGENT)
        .timeout(FETCH_TIMEOUT)
        .build()
        .map_err(|e| e.to_string())?;
    let response = client
        .get(&url)
        .header("Accept", "application/vnd.github+json")
        .send()
        .await
        .map_err(|e| e.to_string())?;
    if !response.status().is_success() {
        return Err(format!("{url} answered {}", response.status()));
    }
    let json: serde_json::Value = response.json().await.map_err(|e| e.to_string())?;
    release_body(&json).ok_or_else(|| format!("release v{version} has no notes"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn notes(version: &str) -> Notes {
        Notes { version: version.into(), notes: "## Fixed\n- Things".into() }
    }

    #[test]
    fn stored_notes_of_the_running_version_show_once() {
        let mut r = Record::default();
        r.remember(notes("1.0.1"));
        assert_eq!(r.startup("1.0.1", true), Startup::Show(notes("1.0.1")));
        assert!(r.just_updated_to("1.0.1"));
        r.acknowledge("1.0.1");
        assert_eq!(r.startup("1.0.1", true), Startup::Nothing);
        assert!(!r.just_updated_to("1.0.1"));
        // Still there for About.
        assert_eq!(r.notes_for("1.0.1"), Some(&notes("1.0.1")));
    }

    #[test]
    fn a_fresh_install_shows_nothing_after_setup_only_after_an_update() {
        let mut r = Record::default();
        r.setup_completed("1.0.0");
        assert_eq!(r.startup("1.0.0", true), Startup::Nothing, "a new user is not told what changed");
        // The next update's notes show once.
        r.remember(notes("1.0.1"));
        assert_eq!(r.startup("1.0.1", true), Startup::Show(notes("1.0.1")));
        // Setup again (a reset settings file) does not move the record backwards or forwards.
        r.setup_completed("1.0.1");
        assert_eq!(r.acknowledged.as_deref(), Some("1.0.0"));
    }

    #[test]
    fn nothing_shows_before_setup_is_complete() {
        let mut r = Record::default();
        assert_eq!(r.startup("1.0.0", false), Startup::Nothing);
        r.remember(notes("1.0.0"));
        assert_eq!(r.startup("1.0.0", false), Startup::Nothing);
    }

    #[test]
    fn without_stored_notes_they_are_fetched_a_few_times_at_most() {
        let mut r = Record::default();
        // A first install (after setup) or a manual install.
        assert_eq!(r.startup("1.0.0", true), Startup::Fetch);
        for _ in 0..MAX_FETCH_ATTEMPTS - 1 {
            r.fetch_failed("1.0.0");
            assert_eq!(r.startup("1.0.0", true), Startup::Fetch);
        }
        r.fetch_failed("1.0.0");
        assert_eq!(r.startup("1.0.0", true), Startup::Nothing);
        // A new version starts counting again.
        assert_eq!(r.startup("1.0.1", true), Startup::Fetch);
    }

    #[test]
    fn notes_of_another_version_are_not_shown() {
        let mut r = Record::default();
        r.remember(notes("1.0.2"));
        // The install of 1.0.2 failed and 1.0.1 still runs: its own notes are fetched.
        assert_eq!(r.startup("1.0.1", true), Startup::Fetch);
        assert!(!r.just_updated_to("1.0.1"));
    }

    #[test]
    fn an_older_version_than_the_acknowledged_one_shows_nothing() {
        let mut r = Record::default();
        r.acknowledge("1.2.0");
        assert_eq!(r.startup("1.1.0", true), Startup::Nothing);
        r.acknowledge("1.1.0");
        assert_eq!(r.acknowledged.as_deref(), Some("1.2.0"), "never moves back");
        assert_eq!(r.startup("1.3.0", true), Startup::Fetch);
    }

    #[test]
    fn empty_notes_count_as_none() {
        let mut r = Record::default();
        r.remember(Notes { version: "1.0.1".into(), notes: "  \n".into() });
        assert_eq!(r.startup("1.0.1", true), Startup::Fetch);
        assert_eq!(r.notes_for("1.0.1"), None);
    }

    #[test]
    fn the_record_round_trips_through_an_atomic_save() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(FILE_NAME);
        assert_eq!(load(&path), Record::default());
        let mut r = Record::default();
        r.remember(notes("1.0.1"));
        r.fetch_failed("1.0.0");
        save(&path, &r).unwrap();
        assert_eq!(load(&path), r);
        r.acknowledge("1.0.1");
        save(&path, &r).unwrap();
        assert_eq!(load(&path), r);
        assert!(!path.with_extension("json.tmp").exists());
        let text = fs::read_to_string(&path).unwrap();
        assert!(text.contains("\"acknowledged\": \"1.0.1\""), "{text}");
    }

    #[test]
    fn a_damaged_record_reads_as_empty() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(FILE_NAME);
        fs::write(&path, b"{not json").unwrap();
        assert_eq!(load(&path), Record::default());
    }

    #[test]
    fn the_release_address_and_body() {
        assert_eq!(
            release_api_url("https://api.github.com", "1.0.0"),
            "https://api.github.com/repos/Iupin/overworld/releases/tags/v1.0.0"
        );
        assert_eq!(
            release_api_url("http://127.0.0.1:9/", "v1.0.1"),
            "http://127.0.0.1:9/repos/Iupin/overworld/releases/tags/v1.0.1"
        );
        let json = serde_json::json!({ "tag_name": "v1.0.0", "body": "## New\r\n- A" });
        assert_eq!(release_body(&json).as_deref(), Some("## New\n- A"));
        assert_eq!(release_body(&serde_json::json!({ "body": null })), None);
        assert_eq!(release_body(&serde_json::json!({ "body": " " })), None);
        assert_eq!(release_body(&serde_json::json!({})), None);
    }
}
