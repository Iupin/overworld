use std::sync::Arc;

use super::*;
use crate::ffmpeg::archive::test_zip;
use crate::ffmpeg::fetch::test_server::{start, Reply, Server};
use crate::ffmpeg::machine::Job;
use crate::ffmpeg::source::{CHECKSUMS_URL_ENV, FALLBACK_URL_ENV, SHA256_ENV, URL_ENV};

/// The fake exe the fake check accepts.
const GOOD: &[u8] = b"MZ good ffmpeg";
/// One the fake check finds lacking.
const LACKING: &[u8] = b"MZ lacking";

#[derive(Default)]
struct FakeHost {
    published: Mutex<Vec<FfmpegStatus>>,
    busy: Mutex<Option<Busy>>,
    custom: Mutex<Option<Option<PathBuf>>>,
    available: Mutex<Vec<(PathBuf, bool)>>,
    /// `release`, `abandoned` and `available`, in order.
    replace_steps: Mutex<Vec<&'static str>>,
}

impl Host for FakeHost {
    fn publish(&self, status: &FfmpegStatus) {
        lock(&self.published).push(status.clone());
    }
    fn busy(&self) -> Option<Busy> {
        *lock(&self.busy)
    }
    fn check(&self, exe: &Path) -> std::result::Result<Capabilities, CapabilityError> {
        match std::fs::read(exe) {
            Ok(b) if b == GOOD => Ok(Capabilities { version: "n9.1-test".into(), h264_encoders: vec!["h264_mf".into()] }),
            Ok(b) if b == LACKING => Err(CapabilityError::Missing(vec!["encoder aac".into(), "filter zoompan".into()])),
            Ok(_) => Err(CapabilityError::NotFfmpeg("not ffmpeg".into())),
            Err(e) => Err(CapabilityError::NotFfmpeg(e.to_string())),
        }
    }
    fn save_custom_path(&self, path: Option<&Path>) -> Result<()> {
        *lock(&self.custom) = Some(path.map(Path::to_path_buf));
        Ok(())
    }
    fn available(&self, info: &FfmpegInfo, fresh: bool) {
        lock(&self.available).push((info.path.clone(), fresh));
        lock(&self.replace_steps).push("available");
    }
    fn release_for_replace(&self) {
        lock(&self.replace_steps).push("release");
    }
    fn replace_abandoned(&self) {
        lock(&self.replace_steps).push("abandoned");
    }
}

fn zip_bytes(dir: &Path, name: &str, exe: &[u8]) -> Vec<u8> {
    let zip = dir.join(name);
    test_zip(&zip, &[(&format!("{}/LICENSE.txt", name.trim_end_matches(".zip")), b"lgpl"), (&format!("{}/bin/ffmpeg.exe", name.trim_end_matches(".zip")), exe)]);
    std::fs::read(zip).unwrap()
}

fn sha(bytes: &[u8]) -> String {
    use sha2::Digest;
    sha2::Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect()
}

struct Rig {
    _data: tempfile::TempDir,
    manager: Arc<Manager<FakeHost>>,
    server: Server,
}

/// A manager whose sources point at a local server: `/pin.zip`, `/latest.zip`,
/// `/checksums.sha256`, routed by `route`.
fn rig(pin_hash: &str, route: impl Fn(&str) -> Reply + Send + Sync + 'static) -> Rig {
    let server = start(route);
    let base = server.base.clone();
    let hash = pin_hash.to_string();
    let sources = Sources::with_overrides(|name| match name {
        URL_ENV => Some(format!("{base}/pin.zip")),
        SHA256_ENV => Some(hash.clone()),
        FALLBACK_URL_ENV => Some(format!("{base}/ffmpeg-n9.1-latest-win64-lgpl-9.1.zip")),
        CHECKSUMS_URL_ENV => Some(format!("{base}/checksums.sha256")),
        _ => None,
    });
    let data = tempfile::tempdir().unwrap();
    let limits = Limits { connect: Duration::from_secs(5), stall: Duration::from_millis(600), max_bytes: 1 << 20 };
    let manager = Arc::new(Manager::new(Store::under(data.path()), sources, limits, FakeHost::default()));
    manager.resolve(None, None);
    Rig { _data: data, manager, server }
}

async fn download(m: &Manager<FakeHost>) {
    let cancel = m.begin_download().unwrap();
    m.run_download(cancel).await;
}

fn files(m: &Manager<FakeHost>) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(&m.store.dir)
        .map(|d| d.map(|e| e.unwrap().file_name().into_string().unwrap()).collect())
        .unwrap_or_default();
    v.sort();
    v
}

fn failed_message(m: &Manager<FakeHost>) -> (String, Vec<String>) {
    match m.status().job {
        Job::Failed { message, missing } => (message, missing),
        other => panic!("not failed: {other:?}"),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn the_pinned_build_is_downloaded_verified_checked_and_installed() {
    let tmp = tempfile::tempdir().unwrap();
    let zip = zip_bytes(tmp.path(), "pin.zip", GOOD);
    let z = zip.clone();
    let r = rig(&sha(&zip), move |_| Reply::Full(200, vec![], z.clone()));
    let m = &r.manager;
    assert!(m.acquire().is_err(), "missing before");
    download(m).await;
    let status = m.status();
    assert_eq!(status.job, Job::Idle);
    let info = status.current.unwrap();
    assert_eq!((info.kind, info.version.as_str()), (Kind::Managed, "n9.1-test"));
    assert_eq!(info.path, m.store.exe());
    assert_eq!(info.source_url.as_deref(), Some(format!("{}/pin.zip", r.server.base).as_str()));
    assert_eq!(std::fs::read(m.store.exe()).unwrap(), GOOD);
    assert_eq!(files(m), ["ffmpeg.exe", "ffmpeg.json", "offered"], "no temporary files left");
    let sidecar = m.store.load_sidecar().unwrap();
    assert_eq!(sidecar.sha256.as_deref(), Some(sha(GOOD).as_str()));
    assert_eq!(*lock(&m.host().available), [(m.store.exe(), true)]);
    assert_eq!(*lock(&m.host().custom), Some(None), "the standard build replaces a custom one");
    // Progress was published with a total.
    assert!(lock(&m.host().published).iter().any(|s| matches!(s.job, Job::Downloading { total: Some(_), .. })));
    let lease = m.acquire().unwrap();
    assert_eq!(lease.path, m.store.exe());
    assert_eq!(m.gate(), Some(Busy::InUse));
    drop(lease);
    assert_eq!(m.gate(), None);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_gone_pin_falls_back_to_the_rolling_build_checked_against_the_publishers_checksum() {
    let tmp = tempfile::tempdir().unwrap();
    let latest = zip_bytes(tmp.path(), "ffmpeg-n9.1-latest-win64-lgpl-9.1.zip", GOOD);
    let sums = format!(
        "{}  ffmpeg-n9.1-latest-win64-lgpl-shared-9.1.zip\n{}  ffmpeg-n9.1-latest-win64-lgpl-9.1.zip\n",
        "0".repeat(64),
        sha(&latest)
    );
    let r = rig(&"1".repeat(64), move |path| match path {
        "/pin.zip" => Reply::Full(404, vec![], vec![]),
        "/checksums.sha256" => Reply::Full(200, vec![], sums.clone().into_bytes()),
        _ => Reply::Full(200, vec![], latest.clone()),
    });
    let m = &r.manager;
    download(m).await;
    let status = m.status();
    let info = status.current.expect("installed");
    assert!(!info.tested);
    assert!(info.source_url.unwrap().ends_with("ffmpeg-n9.1-latest-win64-lgpl-9.1.zip"));
    assert_eq!(status.notice.as_deref(), Some(super::super::machine::UNTESTED_NOTICE));
    assert!(lock(&m.host().published).iter().any(|s| matches!(s.job, Job::Downloading { fallback: true, .. })));
    let seen = r.server.seen.lock().unwrap().clone();
    let gets: Vec<_> = seen.iter().filter(|l| l.starts_with("GET")).cloned().collect();
    assert_eq!(gets, ["GET /pin.zip", "GET /checksums.sha256", "GET /ffmpeg-n9.1-latest-win64-lgpl-9.1.zip"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn no_checksum_line_for_the_fallback_installs_nothing() {
    let r = rig(&"1".repeat(64), |path| match path {
        "/pin.zip" => Reply::Full(410, vec![], vec![]),
        "/checksums.sha256" => Reply::Full(200, vec![], b"abc  other.zip\n".to_vec()),
        _ => Reply::Full(200, vec![], b"never fetched".to_vec()),
    });
    let m = &r.manager;
    download(m).await;
    let (message, _) = failed_message(m);
    assert!(message.contains("does not list ffmpeg-n9.1-latest-win64-lgpl-9.1.zip"), "{message}");
    assert!(m.status().current.is_none());
    assert_eq!(files(m), ["offered"]);
    assert!(!r.server.seen.lock().unwrap().iter().any(|l| l.contains("latest-win64")));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_bad_hash_is_refused_and_leaves_nothing() {
    let tmp = tempfile::tempdir().unwrap();
    let zip = zip_bytes(tmp.path(), "pin.zip", GOOD);
    let r = rig(&"2".repeat(64), move |_| Reply::Full(200, vec![], zip.clone()));
    let m = &r.manager;
    download(m).await;
    let (message, _) = failed_message(m);
    assert!(message.contains("did not match its published checksum"), "{message}");
    assert!(m.status().current.is_none() && lock(&m.host().available).is_empty());
    assert_eq!(files(m), ["offered"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_hostile_archive_is_refused_and_leaves_nothing() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("h.zip");
    test_zip(&path, &[("../../evil.exe", b"x"), ("root/bin/ffmpeg.exe", GOOD)]);
    let zip = std::fs::read(&path).unwrap();
    let r = rig(&sha(&zip), move |_| Reply::Full(200, vec![], zip.clone()));
    let m = &r.manager;
    download(m).await;
    let (message, _) = failed_message(m);
    assert!(message.contains("unsafe file name"), "{message}");
    assert_eq!(files(m), ["offered"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_build_that_lacks_something_is_not_installed_and_says_what() {
    let tmp = tempfile::tempdir().unwrap();
    let zip = zip_bytes(tmp.path(), "pin.zip", LACKING);
    let r = rig(&sha(&zip), move |_| Reply::Full(200, vec![], zip.clone()));
    let m = &r.manager;
    download(m).await;
    let (message, missing) = failed_message(m);
    assert!(message.contains("lacks parts"), "{message}");
    assert_eq!(missing, ["encoder aac", "filter zoompan"]);
    assert_eq!(files(m), ["offered"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stall_fails_with_retry_which_resumes() {
    let tmp = tempfile::tempdir().unwrap();
    let zip = zip_bytes(tmp.path(), "pin.zip", GOOD);
    let hash = sha(&zip);
    let calls = Arc::new(AtomicUsize::new(0));
    let c = calls.clone();
    let z = zip.clone();
    let r = rig(&hash, move |_| {
        if c.fetch_add(1, Ordering::SeqCst) == 0 {
            Reply::StallAfter(z.clone(), z.len() / 2)
        } else {
            Reply::Ranged(z.clone())
        }
    });
    let m = &r.manager;
    download(m).await;
    let (message, _) = failed_message(m);
    assert!(message.contains("stalled") && message.contains("Retry"), "{message}");
    assert!(m.store.part().is_file(), "kept for the retry");
    download(m).await; // Retry
    assert!(m.status().current.is_some(), "{:?}", m.status().job);
    assert!(r.server.seen.lock().unwrap().iter().any(|l| l.to_ascii_lowercase().starts_with("range: bytes=")));
    assert_eq!(files(m), ["ffmpeg.exe", "ffmpeg.json", "offered"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn cancel_stops_the_download_and_deletes_it() {
    let r = rig(&"3".repeat(64), |_| Reply::StallAfter(vec![0u8; 100_000], 1000));
    let m = r.manager.clone();
    let cancel = m.begin_download().unwrap();
    let runner = m.clone();
    let task = tokio::spawn(async move { runner.run_download(cancel).await });
    tokio::time::sleep(Duration::from_millis(200)).await;
    m.cancel();
    task.await.unwrap();
    assert_eq!(m.status().job, Job::Idle);
    assert!(m.status().current.is_none());
    assert_eq!(files(&m), ["offered"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_install_waits_while_ffmpeg_is_in_use() {
    let tmp = tempfile::tempdir().unwrap();
    let zip = zip_bytes(tmp.path(), "pin.zip", GOOD);
    let z = zip.clone();
    let r = rig(&sha(&zip), move |_| Reply::Full(200, vec![], z.clone()));
    let m = r.manager.clone();
    *lock(&m.host().busy) = Some(Busy::Recording);
    let cancel = m.begin_download().unwrap();
    let runner = m.clone();
    let task = tokio::spawn(async move { runner.run_download(cancel).await });
    let deadline = Instant::now() + Duration::from_secs(10);
    while !matches!(m.status().job, Job::Waiting { reason: Busy::Recording, .. }) {
        assert!(Instant::now() < deadline, "never waited: {:?}", m.status().job);
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(!m.store.exe().exists(), "nothing replaced while recording");
    tokio::time::sleep(Duration::from_millis(700)).await;
    assert!(matches!(m.status().job, Job::Waiting { .. }), "still waiting");
    *lock(&m.host().busy) = None;
    task.await.unwrap();
    assert!(m.status().current.is_some());
}

#[tokio::test(flavor = "multi_thread")]
async fn what_still_runs_ffmpeg_lets_go_right_before_it_is_replaced() {
    let tmp = tempfile::tempdir().unwrap();
    let zip = zip_bytes(tmp.path(), "pin.zip", GOOD);
    let z = zip.clone();
    let r = rig(&sha(&zip), move |_| Reply::Full(200, vec![], z.clone()));
    let m = &r.manager;
    download(m).await;
    assert_eq!(*lock(&m.host().replace_steps), ["release", "available"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_replacement_that_cannot_be_put_in_place_gives_ffmpeg_back() {
    let tmp = tempfile::tempdir().unwrap();
    let zip = zip_bytes(tmp.path(), "pin.zip", GOOD);
    let z = zip.clone();
    let r = rig(&sha(&zip), move |_| Reply::Full(200, vec![], z.clone()));
    let m = &r.manager;
    // Something in the way of the rename.
    std::fs::create_dir_all(m.store.exe()).unwrap();
    download(m).await;
    let (message, _) = failed_message(m);
    assert!(message.contains("could not be put in place"), "{message}");
    assert_eq!(*lock(&m.host().replace_steps), ["release", "abandoned"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn nothing_is_let_go_for_a_download_that_fails_or_is_cancelled() {
    let tmp = tempfile::tempdir().unwrap();
    let zip = zip_bytes(tmp.path(), "pin.zip", GOOD);
    let r = rig(&"2".repeat(64), move |_| Reply::Full(200, vec![], zip.clone()));
    download(&r.manager).await;
    assert!(lock(&r.manager.host().replace_steps).is_empty());

    let r = rig(&"3".repeat(64), |_| Reply::StallAfter(vec![0u8; 100_000], 1000));
    let m = r.manager.clone();
    let cancel = m.begin_download().unwrap();
    let runner = m.clone();
    let task = tokio::spawn(async move { runner.run_download(cancel).await });
    tokio::time::sleep(Duration::from_millis(200)).await;
    m.cancel();
    task.await.unwrap();
    assert!(lock(&m.host().replace_steps).is_empty());
}

#[test]
fn start_up_uses_a_valid_custom_file_and_reports_a_vanished_one() {
    let data = tempfile::tempdir().unwrap();
    let store = Store::under(data.path());
    store.ensure_dir().unwrap();
    std::fs::write(store.part(), b"left by a crash").unwrap();
    std::fs::write(store.new_exe(), b"left by a crash").unwrap();
    let own = data.path().join("own.exe");
    std::fs::write(&own, GOOD).unwrap();
    let m = Manager::new(store.clone(), Sources::shipped(), crate::ffmpeg::fetch::LIMITS, FakeHost::default());
    m.resolve(Some(&own), None);
    assert!(!store.part().exists() && !store.new_exe().exists(), "temporary files from a crash are deleted");
    let info = m.status().current.unwrap();
    assert_eq!((info.kind, info.path.clone()), (Kind::Custom, own.clone()));
    assert_eq!(*lock(&m.host().available), [(own.clone(), false)], "found at start-up: not fresh");

    let m = Manager::new(store.clone(), Sources::shipped(), crate::ffmpeg::fetch::LIMITS, FakeHost::default());
    let gone = data.path().join("gone.exe");
    m.resolve(Some(&gone), None);
    let status = m.status();
    assert!(status.current.is_none());
    assert!(status.notice.as_deref().unwrap().contains("was not found"), "{:?}", status.notice);
    assert!(matches!(m.acquire(), Err(AppError::FfmpegMissing(_))));

    std::fs::write(&own, LACKING).unwrap();
    let m = Manager::new(store, Sources::shipped(), crate::ffmpeg::fetch::LIMITS, FakeHost::default());
    m.resolve(Some(&own), None);
    let notice = m.status().notice.unwrap();
    assert!(notice.contains("did not pass its check") && notice.contains("filter zoompan"), "{notice}");
}

#[test]
fn start_up_finds_the_managed_download() {
    let data = tempfile::tempdir().unwrap();
    let store = Store::under(data.path());
    store.ensure_dir().unwrap();
    std::fs::write(store.exe(), GOOD).unwrap();
    store
        .save_sidecar(&Sidecar {
            kind: Kind::Managed,
            source_url: Some(source::PINNED_URL.into()),
            version: "old".into(),
            sha256: None,
            date: "2026-12-14T00:00:00Z".into(),
            tested: true,
        })
        .unwrap();
    let m = Manager::new(store.clone(), Sources::shipped(), crate::ffmpeg::fetch::LIMITS, FakeHost::default());
    m.resolve(None, None);
    let status = m.status();
    let info = status.current.unwrap();
    assert_eq!(info.version, "n9.1-test", "the version is read from the file");
    assert_eq!(info.source_url.as_deref(), Some(source::PINNED_URL));
    assert!(status.notice.is_none());
    // A managed file that fails its check: missing, with a message.
    std::fs::write(store.exe(), b"broken").unwrap();
    let m = Manager::new(store, Sources::shipped(), crate::ffmpeg::fetch::LIMITS, FakeHost::default());
    m.resolve(None, None);
    assert!(m.status().current.is_none());
    assert!(m.status().notice.unwrap().contains("Download it again"));
}

#[test]
fn the_users_own_file_is_checked_stored_and_used_in_place() {
    let data = tempfile::tempdir().unwrap();
    let m = Manager::new(Store::under(data.path()), Sources::shipped(), crate::ffmpeg::fetch::LIMITS, FakeHost::default());
    m.resolve(None, None);
    let wrong = data.path().join("notepad.exe");
    std::fs::write(&wrong, b"MZ some other program").unwrap();
    let err = m.use_custom(&wrong).unwrap_err();
    assert!(err.message().contains("not a working ffmpeg.exe"), "{}", err.message());
    let lacking = data.path().join("old-ffmpeg.exe");
    std::fs::write(&lacking, LACKING).unwrap();
    let err = m.use_custom(&lacking).unwrap_err();
    assert!(err.message().contains("encoder aac, filter zoompan"), "{}", err.message());
    assert!(m.status().current.is_none() && lock(&m.host().custom).is_none(), "nothing changed");

    let own = data.path().join("ffmpeg.exe");
    std::fs::write(&own, GOOD).unwrap();
    *lock(&m.host().busy) = Some(Busy::Exporting);
    let err = m.use_custom(&own).unwrap_err();
    assert!(err.message().contains("being exported"), "{}", err.message());
    *lock(&m.host().busy) = None;
    let status = m.use_custom(&own).unwrap();
    let info = status.current.unwrap();
    assert_eq!((info.kind, info.path.clone()), (Kind::Custom, own.clone()));
    assert_eq!(*lock(&m.host().custom), Some(Some(own.clone())));
    assert!(own.is_file() && !m.store.exe().exists(), "referenced in place, not copied");
    assert_eq!(*lock(&m.host().available), [(own.clone(), true)]);
    // Back to the standard build: none downloaded yet, so a download starts.
    let cancel = m.use_managed().unwrap();
    assert!(cancel.is_some());
    assert!(m.status().job.running());
}

/// An empty or relative own path (a hand-edited settings file) is never used: at start-up it
/// counts as unset, and picking one is refused.
#[test]
fn an_empty_or_relative_own_path_is_never_used() {
    let data = tempfile::tempdir().unwrap();
    let store = Store::under(data.path());
    store.ensure_dir().unwrap();
    std::fs::write(store.exe(), GOOD).unwrap();
    let m = Manager::new(store.clone(), Sources::shipped(), crate::ffmpeg::fetch::LIMITS, FakeHost::default());
    for custom in ["", "ffmpeg.exe"] {
        m.resolve(Some(Path::new(custom)), None);
        let status = m.status();
        assert_eq!(status.current.map(|i| i.kind), Some(Kind::Managed), "{custom:?}");
        assert!(status.notice.is_none(), "{custom:?}");
    }
    let err = m.use_custom(Path::new("ffmpeg.exe")).unwrap_err();
    assert!(matches!(err, AppError::InvalidInput(_)), "{err:?}");
    assert!(lock(&m.host().custom).is_none(), "nothing stored");
}

#[test]
fn back_to_the_standard_build_uses_the_downloaded_one_when_present() {
    let data = tempfile::tempdir().unwrap();
    let store = Store::under(data.path());
    store.ensure_dir().unwrap();
    std::fs::write(store.exe(), GOOD).unwrap();
    store
        .save_sidecar(&Sidecar { kind: Kind::Managed, source_url: Some("u".into()), version: "v".into(), sha256: None, date: "d".into(), tested: true })
        .unwrap();
    let own = data.path().join("own.exe");
    std::fs::write(&own, GOOD).unwrap();
    let m = Manager::new(store.clone(), Sources::shipped(), crate::ffmpeg::fetch::LIMITS, FakeHost::default());
    m.resolve(Some(&own), None);
    assert_eq!(m.status().current.unwrap().kind, Kind::Custom);
    assert!(m.use_managed().unwrap().is_none(), "no download needed");
    let info = m.status().current.unwrap();
    assert_eq!((info.kind, info.path), (Kind::Managed, store.exe()));
    assert_eq!(*lock(&m.host().custom), Some(None));
    assert_eq!(lock(&m.host().available).last().unwrap(), &(store.exe(), false));
}

#[test]
fn the_existing_install_offer_is_made_once_and_only_when_missing_after_setup() {
    let data = tempfile::tempdir().unwrap();
    let m = Manager::new(Store::under(data.path()), Sources::shipped(), crate::ffmpeg::fetch::LIMITS, FakeHost::default());
    assert!(!m.take_offer(true), "not while start-up is still checking");
    m.resolve(None, None);
    assert!(!m.take_offer(false), "not before setup is complete");
    assert!(m.take_offer(true));
    assert!(!m.take_offer(true), "only once");
    // A download started from setup counts as offered.
    let data = tempfile::tempdir().unwrap();
    let m = Manager::new(Store::under(data.path()), Sources::shipped(), crate::ffmpeg::fetch::LIMITS, FakeHost::default());
    m.resolve(None, None);
    let _cancel = m.begin_download().unwrap();
    m.cancel();
    *lock(&m.machine) = Machine { status: FfmpegStatus { job: Job::Idle, ..m.status() } };
    assert!(!m.take_offer(true));
}
