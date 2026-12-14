//! Import runs against synthetic Medal folders (see `fixture`), with a fake FFmpeg.

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use sha2::{Digest, Sha256};

use super::fixture::{FakeMedal, ListedClip, CREATED};
use super::*;

/// Well after the fake clips were written, so none counts as being written.
fn later() -> i64 {
    copy::unix_seconds(Some(SystemTime::now())) + 3600
}

/// Reads any file not starting with "BAD" as a 30 s video; thumbnails are small files.
struct FakeMedia {
    thumbs: PathBuf,
    probed: RefCell<Vec<PathBuf>>,
}

impl FakeMedia {
    fn new(thumbs: &Path) -> Self {
        FakeMedia { thumbs: thumbs.to_path_buf(), probed: RefCell::new(Vec::new()) }
    }
}

impl Media for FakeMedia {
    fn probe(&self, file: &Path) -> Option<i64> {
        self.probed.borrow_mut().push(file.to_path_buf());
        let bytes = fs::read(file).ok()?;
        assert!(!bytes.starts_with(b"PANIC"), "a fake FFmpeg failure");
        (!bytes.starts_with(b"BAD")).then_some(30_000)
    }
    fn thumbnail(&self, clip: &Path, _: i64) -> Option<PathBuf> {
        fs::create_dir_all(&self.thumbs).ok()?;
        let jpg = self.thumbs.join(format!("{}.jpg", clip.file_stem()?.to_string_lossy()));
        fs::write(&jpg, b"jpg").ok()?;
        Some(jpg)
    }
}

/// A library and clips folder to import into, and what the run reported.
struct Dest {
    _dir: tempfile::TempDir,
    clips: PathBuf,
    media: FakeMedia,
    library: Library,
    gate: Mutex<()>,
    free: Cell<Option<u64>>,
    /// Free space after the first look (the drive filling during the import).
    free_later: Cell<Option<Option<u64>>>,
    free_calls: Cell<u32>,
    searched: RefCell<Vec<String>>,
    artwork: RefCell<Vec<String>>,
    backgrounds: RefCell<Vec<bool>>,
    recording: Cell<bool>,
    changed: Cell<u32>,
    progress: RefCell<Vec<ImportProgress>>,
}

impl Dest {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let clips = dir.path().join("Overworld clips");
        fs::create_dir_all(&clips).unwrap();
        Dest {
            media: FakeMedia::new(&dir.path().join("thumbs")),
            clips,
            _dir: dir,
            library: Library::open_in_memory().unwrap(),
            gate: Mutex::new(()),
            free: Cell::new(Some(1 << 40)),
            free_later: Cell::new(None),
            free_calls: Cell::new(0),
            searched: RefCell::new(Vec::new()),
            artwork: RefCell::new(Vec::new()),
            backgrounds: RefCell::new(Vec::new()),
            recording: Cell::new(false),
            changed: Cell::new(0),
            progress: RefCell::new(Vec::new()),
        }
    }

    fn preview(&self, medal: &FakeMedal) -> ImportPreview {
        let found = discover::discover(medal.folder(), Some(medal.appdata()), Duration::ZERO).unwrap();
        let free = |_: &Path| self.free.get();
        preview(&found, &Environment { library: &self.library, clips_dir: &self.clips, free_space: &free, now: later() }).unwrap()
    }

    /// Imports with installed `installed` games; the store knows `store` (name → app id);
    /// `cancel_after` cancels once that many progress reports were made.
    fn import_with(&self, medal: &FakeMedal, installed: &[Game], store: &[(&str, u32)], cancel_after: Option<usize>) -> Result<ImportSummary> {
        let found = discover::discover(medal.folder(), Some(medal.appdata()), Duration::ZERO)?;
        let free = |_: &Path| {
            self.free_calls.set(self.free_calls.get() + 1);
            match self.free_later.get() {
                Some(later) if self.free_calls.get() > 1 => later,
                _ => self.free.get(),
            }
        };
        let env = Environment { library: &self.library, clips_dir: &self.clips, free_space: &free, now: later() };
        let reports = Cell::new(0usize);
        let mut search = |name: &str| {
            self.searched.borrow_mut().push(name.to_string());
            store.iter().find(|(n, _)| *n == name).map(|(_, id)| *id)
        };
        let fetch = |g: &Game| self.artwork.borrow_mut().push(g.id.clone());
        let cancelled = || cancel_after.is_some_and(|n| reports.get() >= n);
        let mut progress = |p: &ImportProgress| {
            reports.set(reports.get() + 1);
            self.progress.borrow_mut().push(p.clone());
        };
        let recording = || self.recording.get();
        let background = |on: bool| self.backgrounds.borrow_mut().push(on);
        let changed = || self.changed.set(self.changed.get() + 1);
        run(
            &found,
            &env,
            Run {
                media: &self.media,
                installed,
                search: &mut search,
                fetch_artwork: &fetch,
                cancelled: &cancelled,
                progress: &mut progress,
                library_gate: &self.gate,
                recording: &recording,
                background: &background,
                changed: &changed,
            },
        )
    }

    fn import(&self, medal: &FakeMedal) -> ImportSummary {
        self.import_with(medal, &[], &[], None).unwrap()
    }

    /// Every file under the clips folder, relative.
    fn files(&self) -> Vec<String> {
        let mut out = Vec::new();
        walk(&self.clips, &mut |p| out.push(p.strip_prefix(&self.clips).unwrap().to_string_lossy().into_owned()));
        out.sort();
        out
    }
}

fn walk(dir: &Path, f: &mut dyn FnMut(&Path)) {
    for e in fs::read_dir(dir).unwrap().flatten() {
        let p = e.path();
        if p.is_dir() {
            walk(&p, f);
        } else {
            f(&p);
        }
    }
}

/// Names, sizes, times and contents of every file and folder under `root`.
fn snapshot(root: &Path) -> BTreeMap<String, (u64, SystemTime, SystemTime, bool, String)> {
    let mut out = BTreeMap::new();
    fn go(root: &Path, dir: &Path, out: &mut BTreeMap<String, (u64, SystemTime, SystemTime, bool, String)>) {
        for e in fs::read_dir(dir).unwrap().flatten() {
            let p = e.path();
            let m = fs::metadata(&p).unwrap();
            let hash = if m.is_file() { Sha256::digest(fs::read(&p).unwrap()).iter().map(|b| format!("{b:02x}")).collect() } else { String::new() };
            let rel = p.strip_prefix(root).unwrap().to_string_lossy().into_owned();
            out.insert(rel, (m.len(), m.modified().unwrap(), m.created().unwrap(), m.permissions().readonly(), hash));
            if m.is_dir() {
                go(root, &p, out);
            }
        }
    }
    go(root, root, &mut out);
    out
}

fn ember(medal: &FakeMedal) {
    medal.add_game("cat-1", "Ember Run", None);
    medal.add_game("cat-2", "Moss Lantern", None);
    medal.add_game("cat-3", "Quiet Valley", None);
}

#[test]
fn the_preview_counts_new_already_imported_cloud_only_and_skipped_clips() {
    let medal = FakeMedal::new();
    ember(&medal);
    medal.add_clip(ListedClip::local("Ember Run", "MedalTVEmberRun20261201120000000.mp4"));
    medal.add_clip(ListedClip { category: "cat-2", ..ListedClip::local("Moss Lantern", "MedalTVMossLantern20261201120000000.mp4") });
    medal.add_clip(ListedClip { bytes: Vec::new(), ..ListedClip::local("Ember Run", "MedalTVEmberRun20261201130000000.mp4") });
    medal.add_clip(ListedClip::cloud_only("Ember Run", "MedalTVEmberRun20261201140000000.mp4"));
    medal.write_index();
    let dest = Dest::new();
    dest.free.set(Some(50 * 1024 * 1024 * 1024));

    let p = dest.preview(&medal);
    assert!(p.index_found);
    assert_eq!((p.clips, p.new_clips, p.games, p.already_imported, p.cloud_only), (3, 2, 2, 0, 1));
    let sizes = ["MedalTVEmberRun20261201120000000.mp4", "MedalTVMossLantern20261201120000000.mp4"].map(|f| format!("video of {f}").len() as u64);
    assert_eq!(p.total_bytes, sizes.iter().sum::<u64>());
    assert_eq!(p.needed_bytes, p.total_bytes + SPACE_MARGIN);
    assert_eq!(p.free_bytes, Some(50 * 1024 * 1024 * 1024));
    assert_eq!(p.skipped, [ImportIssue { file: "MedalTVEmberRun20261201130000000.mp4".into(), reason: EMPTY_REASON.into() }]);

    dest.import(&medal);
    let again = dest.preview(&medal);
    assert_eq!((again.new_clips, again.already_imported, again.games, again.needed_bytes), (0, 2, 0, 0));
}

#[test]
fn clips_go_in_under_their_game_with_medals_title_date_and_origin() {
    let medal = FakeMedal::new();
    ember(&medal);
    let titled = medal.add_clip(ListedClip { title: "Big: jump?", ..ListedClip::local("Ember Run", "MedalTVEmberRun20261201120000000.mp4") });
    medal.add_clip(ListedClip { title: "  untitled ", ..ListedClip::local("Ember Run", "MedalTVEmberRun20261201130000000.mp4") });
    medal.write_index();
    let dest = Dest::new();

    let summary = dest.import_with(&medal, &[], &[("Ember Run", 4242)], None).unwrap();
    assert_eq!((summary.imported, summary.total, summary.already_imported), (2, 2, 0));
    assert!(summary.skipped.is_empty() && summary.failed.is_empty() && !summary.cancelled);

    let clips = dest.library.list_clips().unwrap();
    assert_eq!(clips.len(), 2);
    for clip in &clips {
        assert_eq!(clip.origin, Some(ClipOrigin::Medal));
        assert_eq!(clip.game_id, "steam:4242");
        assert_eq!(clip.game_name, "Ember Run");
        assert_eq!(clip.created_at, CREATED, "Medal's date, not the copy's");
        assert_eq!(clip.duration_ms, 30_000);
        assert!(clip.tracks.is_empty());
        assert!(clip.thumbnail_path.as_ref().is_some_and(|t| t.is_file()), "a thumbnail is made");
        assert_eq!(clip.path.parent().unwrap(), dest.clips.join("Ember Run"));
    }
    let names: Vec<&str> = clips.iter().map(|c| c.name.as_str()).collect();
    assert!(names.contains(&"Big jump"), "{names:?}");
    let usual = clip_name(&discover_one(&medal, "MedalTVEmberRun20261201130000000.mp4"), "Ember Run", CREATED);
    assert!(usual.starts_with("Ember Run 2026-12-0"), "{usual}");
    assert!(names.contains(&usual.as_str()), "{names:?}");

    let copied = clips.iter().find(|c| c.name == "Big jump").unwrap();
    assert_eq!(fs::read(&copied.path).unwrap(), titled.bytes);
    let src_time = fs::metadata(medal.clip_path(&titled)).unwrap().modified().unwrap();
    assert_eq!(fs::metadata(&copied.path).unwrap().modified().unwrap(), src_time, "the copy keeps the file time");
    assert_eq!(dest.files().iter().filter(|f| f.contains(".tmp")).count(), 0);
    assert!(dest.changed.get() >= 2);
    let last = dest.progress.borrow().last().cloned().unwrap();
    assert_eq!((last.done, last.total), (2, 2));
    assert_eq!(last.bytes_done, last.bytes_total);
}

fn discover_one(medal: &FakeMedal, file: &str) -> Candidate {
    discover::discover(medal.folder(), Some(medal.appdata()), Duration::ZERO)
        .unwrap()
        .candidates
        .into_iter()
        .find(|c| c.file_name == file)
        .unwrap()
}

#[test]
fn names_follow_the_librarys_rules_and_never_overwrite() {
    let medal = FakeMedal::new();
    ember(&medal);
    medal.add_clip(ListedClip { title: "Same", ..ListedClip::local("Ember Run", "MedalTVEmberRun20261201120000000.mp4") });
    medal.add_clip(ListedClip { title: "Same", ..ListedClip::local("Ember Run", "MedalTVEmberRun20261201130000000.mp4") });
    medal.add_clip(ListedClip { title: "CON", ..ListedClip::local("Ember Run", "MedalTVEmberRun20261201140000000.mp4") });
    medal.write_index();
    let dest = Dest::new();
    // The user's own clip of that name is already there.
    fs::create_dir_all(dest.clips.join("Ember Run")).unwrap();
    fs::write(dest.clips.join("Ember Run").join("Same.mp4"), b"mine").unwrap();

    dest.import(&medal);
    assert_eq!(fs::read(dest.clips.join("Ember Run").join("Same.mp4")).unwrap(), b"mine");
    let mut names: Vec<String> = dest.library.list_clips().unwrap().into_iter().map(|c| c.name).collect();
    names.sort();
    assert_eq!(names, ["CON_", "Same (2)", "Same (3)"]);
}

#[test]
fn the_date_comes_from_the_list_else_the_file_name_else_the_file() {
    let mut c = Candidate {
        path: PathBuf::from(r"C:\M\Clips\G\MedalTVG20261201120000000.mp4"),
        file_name: "MedalTVG20261201120000000.mp4".into(),
        size: 1,
        mtime: 5,
        folder: "G".into(),
        edit: false,
        uuid: None,
        title: None,
        created_at: Some(7),
        game: "G".into(),
        game_alt: None,
        listed_size: None,
    };
    assert_eq!(created_at(&c), 7);
    c.created_at = None;
    assert_eq!(Some(created_at(&c)), discover::time_from_file_name(&c.file_name));
    c.file_name = "clip.mp4".into();
    assert_eq!(created_at(&c), 5);
    c.title = Some(String::new());
    assert!(clip_name(&c, "Ember Run", CREATED).starts_with("Ember Run 20"));
    c.title = Some("UNTITLED".into());
    assert!(clip_name(&c, "Ember Run", CREATED).starts_with("Ember Run 20"));
    c.title = Some("My *best* run".into());
    assert_eq!(clip_name(&c, "Ember Run", CREATED), "My best run");
}

#[test]
fn a_second_import_copies_nothing_again_even_clips_deleted_in_overworld() {
    let medal = FakeMedal::new();
    ember(&medal);
    medal.add_clip(ListedClip::local("Ember Run", "MedalTVEmberRun20261201120000000.mp4"));
    medal.add_clip(ListedClip::local("Ember Run", "MedalTVEmberRun20261201130000000.mp4"));
    medal.write_index();
    let dest = Dest::new();
    assert_eq!(dest.import(&medal).imported, 2);
    let first = dest.library.list_clips().unwrap()[0].clone();
    dest.library.delete_clip_with(first.id, |p| Ok(fs::remove_file(p)?)).unwrap();

    let again = dest.import(&medal);
    assert_eq!((again.imported, again.already_imported, again.total), (0, 2, 2));
    assert_eq!(dest.library.list_clips().unwrap().len(), 1);

    // Without Medal's list (unreadable) the files are still recognised.
    medal.write_clips_raw(b"garbage");
    let blind = dest.import(&medal);
    assert_eq!((blind.imported, blind.already_imported), (0, 2));
}

#[test]
fn a_cancel_mid_file_leaves_nothing_and_a_new_import_resumes() {
    let medal = FakeMedal::new();
    ember(&medal);
    let big = vec![9u8; 4 * 1024 * 1024 * 2 + 5];
    medal.add_clip(ListedClip::local("Ember Run", "MedalTVEmberRun20261201120000000.mp4"));
    medal.add_clip(ListedClip { bytes: big, ..ListedClip::local("Ember Run", "MedalTVEmberRun20261201130000000.mp4") });
    medal.add_clip(ListedClip::local("Ember Run", "MedalTVEmberRun20261201140000000.mp4"));
    medal.write_index();
    let dest = Dest::new();
    let before = snapshot(medal.appdata());

    // Reports: start, file 1 bytes, file 1 done, file 2 first chunk → cancel during file 2.
    let summary = dest.import_with(&medal, &[], &[], Some(4)).unwrap();
    assert!(summary.cancelled);
    assert_eq!((summary.imported, summary.not_started), (1, 2));
    assert_eq!(dest.library.list_clips().unwrap().len(), 1);
    assert_eq!(dest.files().iter().filter(|f| f.ends_with(".mp4")).count(), 1, "{:?}", dest.files());
    assert!(dest.files().iter().all(|f| !f.contains(".tmp")));
    assert_eq!(snapshot(medal.appdata()), before, "Medal's folders are unchanged");

    let resumed = dest.import(&medal);
    assert_eq!((resumed.imported, resumed.already_imported, resumed.cancelled), (2, 1, false));
    assert_eq!(dest.library.list_clips().unwrap().len(), 3);
}

#[test]
fn a_cancel_between_files_stops_before_the_next() {
    let medal = FakeMedal::new();
    ember(&medal);
    medal.add_clip(ListedClip::local("Ember Run", "MedalTVEmberRun20261201120000000.mp4"));
    medal.add_clip(ListedClip::local("Ember Run", "MedalTVEmberRun20261201130000000.mp4"));
    medal.write_index();
    let dest = Dest::new();
    let summary = dest.import_with(&medal, &[], &[], Some(1)).unwrap();
    assert!(summary.cancelled);
    assert_eq!((summary.imported, summary.not_started), (0, 2));
    assert!(dest.library.list_clips().unwrap().is_empty());
    assert!(dest.files().is_empty(), "{:?}", dest.files());
}

#[test]
fn unreadable_in_use_and_locked_files_are_skipped_with_reasons() {
    let medal = FakeMedal::new();
    ember(&medal);
    medal.add_clip(ListedClip { bytes: b"BAD bytes".to_vec(), ..ListedClip::local("Ember Run", "MedalTVEmberRun20261201120000000.mp4") });
    let locked = medal.add_clip(ListedClip::local("Ember Run", "MedalTVEmberRun20261201130000000.mp4"));
    medal.add_clip(ListedClip::local("Ember Run", "MedalTVEmberRun20261201140000000.mp4"));
    medal.write_index();
    // A clip Medal is still writing: just modified, and larger than its list says.
    let growing = medal.write_file("Clips/Ember Run/MedalTVEmberRun20261201150000000.mp4", b"partial");
    let dest = Dest::new();
    let _writer = {
        use std::os::windows::fs::OpenOptionsExt;
        fs::OpenOptions::new().write(true).share_mode(0).open(medal.clip_path(&locked)).unwrap()
    };

    // The growing file is new (modified now): judged against the real clock.
    let found = discover::discover(medal.folder(), Some(medal.appdata()), Duration::ZERO).unwrap();
    let free = |_: &Path| Some(1u64 << 40);
    let now = copy::unix_seconds(Some(SystemTime::now()));
    let p = preview(&found, &Environment { library: &dest.library, clips_dir: &dest.clips, free_space: &free, now }).unwrap();
    assert!(p.skipped.iter().any(|i| i.file.ends_with("150000000.mp4") && i.reason == IN_USE_REASON), "{:?}", p.skipped);

    let summary = dest.import(&medal);
    let reason = |f: &str| summary.skipped.iter().find(|i| i.file.ends_with(f)).map(|i| i.reason.clone());
    assert_eq!(reason("120000000.mp4").as_deref(), Some(UNREADABLE_REASON));
    assert_eq!(reason("130000000.mp4").as_deref(), Some(IN_USE_REASON));
    assert_eq!(summary.imported, 2, "the plain clip and the one no longer recent");
    assert!(dest.files().iter().all(|f| !f.contains(".tmp")));
    assert_eq!(dest.library.list_clips().unwrap().len(), 2);
    let _ = growing;
}

#[test]
fn not_enough_free_space_refuses_before_copying_or_stops_cleanly() {
    let medal = FakeMedal::new();
    ember(&medal);
    medal.add_clip(ListedClip::local("Ember Run", "MedalTVEmberRun20261201120000000.mp4"));
    medal.add_clip(ListedClip::local("Ember Run", "MedalTVEmberRun20261201130000000.mp4"));
    medal.write_index();
    let dest = Dest::new();
    dest.free.set(Some(SPACE_MARGIN));
    let refused = dest.import_with(&medal, &[], &[], None).unwrap_err();
    assert!(refused.message().starts_with("[import-space]"), "{}", refused.message());
    assert!(dest.files().is_empty());

    // Enough up front, but the drive fills before a file (another recording saved meanwhile):
    // the margin check per file stops the import.
    let tight = Dest::new();
    tight.free.set(Some(SPACE_MARGIN + 1000));
    tight.free_later.set(Some(Some(FILE_MARGIN)));
    let summary = tight.import_with(&medal, &[], &[], None).unwrap();
    assert_eq!(summary.imported, 0);
    assert_eq!(summary.failed.len(), 2);
    assert!(summary.failed.iter().all(|i| i.reason == NO_SPACE_REASON));
    assert!(tight.files().is_empty());
}

#[test]
fn games_are_matched_once_and_artwork_is_fetched_once_per_matched_game() {
    let medal = FakeMedal::new();
    ember(&medal);
    for (i, f) in ["MedalTVEmberRun20261201120000000.mp4", "MedalTVEmberRun20261201130000000.mp4", "MedalTVEmberRun20261201140000000.mp4"].into_iter().enumerate() {
        let _ = i;
        medal.add_clip(ListedClip::local("Ember Run", f));
    }
    medal.add_clip(ListedClip { category: "cat-2", ..ListedClip::local("Moss Lantern", "MedalTVMossLantern20261201120000000.mp4") });
    medal.add_clip(ListedClip { category: "cat-3", ..ListedClip::local("Quiet Valley", "MedalTVQuietValley20261201120000000.mp4") });
    medal.write_index();
    let dest = Dest::new();
    let installed = [Game {
        id: "epic:moss".into(),
        name: "Moss Lantern".into(),
        install_dir: PathBuf::from(r"C:\Games\Moss"),
        source: crate::types::GameSource::Epic,
        steam_app_id: None,
    }];

    let summary = dest.import_with(&medal, &installed, &[("Ember Run", 4242)], None).unwrap();
    assert_eq!(summary.imported, 5);
    assert_eq!(*dest.searched.borrow(), ["Ember Run", "Quiet Valley"], "one search per game not installed");
    let mut art = dest.artwork.borrow().clone();
    art.sort();
    assert_eq!(art, ["epic:moss", "steam:4242"], "no artwork for a game known only by Medal's name");
    let quiet = dest.library.list_clips().unwrap().into_iter().find(|c| c.game_name == "Quiet Valley").unwrap();
    assert_eq!(quiet.game_id, "folder:quiet valley");
    assert!(quiet.path.starts_with(dest.clips.join("Quiet Valley")));
}

#[test]
fn copies_run_at_background_priority_while_something_is_recorded() {
    let medal = FakeMedal::new();
    ember(&medal);
    medal.add_clip(ListedClip::local("Ember Run", "MedalTVEmberRun20261201120000000.mp4"));
    medal.write_index();
    let dest = Dest::new();
    dest.import(&medal);
    assert!(dest.backgrounds.borrow().is_empty(), "normal priority without a recording");
    medal.add_clip(ListedClip::local("Ember Run", "MedalTVEmberRun20261201130000000.mp4"));
    medal.write_index();
    dest.recording.set(true);
    dest.import(&medal);
    assert_eq!(*dest.backgrounds.borrow(), [true, false], "back to normal at the end");
}

#[test]
#[allow(clippy::permissions_set_readonly_false)] // Windows: clears the read-only attribute
fn medals_folders_are_never_changed_by_an_import_a_cancel_or_a_failure() {
    let medal = FakeMedal::new();
    ember(&medal);
    medal.add_clip(ListedClip::local("Ember Run", "MedalTVEmberRun20261201120000000.mp4"));
    medal.add_clip(ListedClip { bytes: vec![3u8; 9 * 1024 * 1024], ..ListedClip::local("Ember Run", "MedalTVEmberRun20261201130000000.mp4") });
    medal.add_clip(ListedClip { bytes: b"BAD".to_vec(), ..ListedClip::local("Ember Run", "MedalTVEmberRun20261201140000000.mp4") });
    medal.add_clip(ListedClip::cloud_only("Ember Run", "MedalTVEmberRun20261201150000000.mp4"));
    medal.write_file(".Thumbnails/MedalTVEmberRun20261201120000000.jpg", b"jpg");
    // Edits: one to import, one in another container, one unreadable, a project subfolder.
    medal.add_clip(ListedClip { category: "cat-2", ..ListedClip::edit("MedalTVMossLantern20261201120000000.mp4") });
    medal.write_edit("MedalTVEmberRun20261201160000000.mp4", &[4u8; 5 * 1024 * 1024]);
    medal.write_edit("MedalTVEmberRun20261201170000000.mkv", b"mkv");
    medal.write_edit("MedalTVEmberRun20261201180000000.mp4", b"BAD edit");
    medal.write_file("Edits/project/inner.mp4", b"x");
    medal.write_index();
    // Medal's files marked read-only: the import needs no write access to them.
    walk(medal.appdata(), &mut |p| {
        let mut perms = fs::metadata(p).unwrap().permissions();
        perms.set_readonly(true);
        fs::set_permissions(p, perms).unwrap();
    });
    let before = snapshot(medal.appdata());

    // A cancelled import.
    let dest = Dest::new();
    assert!(dest.import_with(&medal, &[], &[], Some(4)).unwrap().cancelled);
    assert_eq!(snapshot(medal.appdata()), before);
    // A failed one (the clips folder is a file, so nothing can be written).
    let broken = Dest::new();
    fs::remove_dir(&broken.clips).unwrap();
    fs::write(&broken.clips, b"not a folder").unwrap();
    let failed = broken.import(&medal);
    assert_eq!(failed.imported, 0);
    assert!(!failed.failed.is_empty());
    assert_eq!(snapshot(medal.appdata()), before);
    // A full one.
    let full = dest.import(&medal);
    assert_eq!(full.imported + full.already_imported, 4, "{full:?}");
    assert_eq!((full.edits, full.skipped.len()), (4, 3), "{full:?}");
    assert_eq!(snapshot(medal.appdata()), before);
    // And a second one, which copies nothing.
    let again = dest.import(&medal);
    assert_eq!((again.imported, again.already_imported), (0, 4));
    assert_eq!(snapshot(medal.appdata()), before);

    walk(medal.appdata(), &mut |p| {
        let mut perms = fs::metadata(p).unwrap().permissions();
        perms.set_readonly(false);
        fs::set_permissions(p, perms).unwrap();
    });
}

#[test]
fn a_medal_folder_inside_the_clips_folder_or_around_it_is_refused() {
    assert!(check_folders(Path::new(r"D:\Clips\Medal"), Path::new(r"D:\clips")).is_err());
    assert!(check_folders(Path::new(r"D:\Media"), Path::new(r"D:\Media\Overworld\")).is_err());
    assert!(check_folders(Path::new(r"D:\Medal"), Path::new(r"D:\Medal")).is_err());
    assert!(check_folders(Path::new(r"D:\Medal"), Path::new(r"D:\MedalClips")).is_ok());
    let medal = FakeMedal::new();
    let dest = Dest::new();
    let found = discover::discover(medal.folder(), None, Duration::ZERO).unwrap();
    let free = |_: &Path| None;
    let env = Environment { library: &dest.library, clips_dir: medal.folder(), free_space: &free, now: 0 };
    assert!(preview(&found, &env).unwrap_err().message().starts_with("[import-folder]"));
}

#[test]
fn the_editor_and_the_audio_switches_are_refused_for_imported_clips() {
    let dir = tempfile::tempdir().unwrap();
    let lib = Library::open_in_memory().unwrap();
    let recorded = lib.add_clip(crate::library::db::tests::new_clip(dir.path(), "a", 1)).unwrap();
    let mut imported = recorded.clone();
    imported.origin = Some(ClipOrigin::Medal);
    assert!(refuse_editor(&recorded).is_ok() && refuse_mix(&recorded).is_ok());
    let e = refuse_editor(&imported).unwrap_err();
    assert_eq!(serde_json::to_value(&e).unwrap()["message"], NO_EDITOR_MESSAGE);
    let m = refuse_mix(&imported).unwrap_err();
    assert_eq!(serde_json::to_value(&m).unwrap()["message"], NO_MIX_MESSAGE);
}

#[test]
fn a_rescan_while_clips_are_imported_never_sees_a_half_copied_file() {
    // The temporary name is one a rescan skips.
    let medal = FakeMedal::new();
    ember(&medal);
    medal.add_clip(ListedClip { bytes: vec![1u8; 9 * 1024 * 1024], ..ListedClip::local("Ember Run", "MedalTVEmberRun20261201120000000.mp4") });
    medal.write_index();
    let dest = Dest::new();
    let seen = RefCell::new(Vec::new());
    let found = discover::discover(medal.folder(), Some(medal.appdata()), Duration::ZERO).unwrap();
    let free = |_: &Path| Some(1u64 << 40);
    let env = Environment { library: &dest.library, clips_dir: &dest.clips, free_space: &free, now: later() };
    let mut progress = |p: &ImportProgress| {
        if p.bytes_done > 0 && p.bytes_done < p.bytes_total {
            dest.library.rescan(&dest.clips, |_| None).unwrap();
            seen.borrow_mut().push(dest.library.list_clips().unwrap().len());
        }
    };
    let mut search = |_: &str| None;
    run(
        &found,
        &env,
        Run {
            media: &dest.media,
            installed: &[],
            search: &mut search,
            fetch_artwork: &|_| {},
            cancelled: &|| false,
            progress: &mut progress,
            library_gate: &dest.gate,
            recording: &|| false,
            background: &|_| {},
            changed: &|| {},
        },
    )
    .unwrap();
    assert!(!seen.borrow().is_empty());
    assert!(seen.borrow().iter().all(|n| *n == 0));
    assert_eq!(dest.library.list_clips().unwrap().len(), 1);
}

#[test]
fn clips_medal_lists_on_this_pc_whose_file_is_gone_are_counted_not_listed() {
    let medal = FakeMedal::new();
    ember(&medal);
    medal.add_clip(ListedClip::local("Ember Run", "MedalTVEmberRun20261201120000000.mp4"));
    // Listed as on this PC (not uploaded), file deleted.
    medal.add_clip(ListedClip { file: false, ..ListedClip::local("Ember Run", "MedalTVEmberRun20261201130000000.mp4") });
    medal.add_clip(ListedClip { file: false, ..ListedClip::local("Ember Run", "MedalTVEmberRun20261201140000000.mp4") });
    medal.write_index();
    let dest = Dest::new();
    let p = dest.preview(&medal);
    assert_eq!((p.missing, p.skipped.len(), p.clips), (2, 0, 1));
    let s = dest.import(&medal);
    assert_eq!((s.missing, s.skipped.len(), s.imported, s.total), (2, 0, 1, 1));
}


/// Every clip found on this PC is in exactly one of the summary's categories, and the edits
/// are a part of them.
fn assert_adds_up(s: &ImportSummary) {
    let sum = s.imported + s.already_imported + s.skipped.len() as u32 + s.failed.len() as u32 + s.not_started;
    assert_eq!(sum, s.total, "{s:?}");
    assert!(s.edits <= s.total && s.imported_edits <= s.imported && s.imported_edits <= s.edits, "{s:?}");
}

/// The edits alone add up too: imported, already imported (`already`), skipped or failed (by
/// file name), not started (`not_started`).
fn assert_edits_add_up(s: &ImportSummary, edit_files: &[&str], already: u32, not_started: u32) {
    let issues = s.skipped.iter().chain(&s.failed).filter(|i| edit_files.contains(&i.file.as_str())).count() as u32;
    assert_eq!(s.imported_edits + already + issues + not_started, s.edits, "{s:?}");
}

const MIXED_EDITS: [&str; 3] =
    ["MedalTVEmberRun20261201090000000.mp4", "MedalTVMossLantern20261201100000000.mp4", "MedalTVMossLantern20261201110000000.mkv"];

/// Five clips sorted by name: three new (12, 13, 14 h), then an empty one (15 h) and one
/// imported before (16 h); after them three edits: one imported before (9 h), one new (10 h)
/// and one in another container (11 h). So an early stop has already-imported and skipped
/// clips and edits after it.
fn mixed(medal: &FakeMedal, dest: &Dest) {
    ember(medal);
    medal.add_clip(ListedClip::local("Ember Run", "MedalTVEmberRun20261201160000000.mp4"));
    medal.write_edit(MIXED_EDITS[0], b"edit imported before");
    medal.write_index();
    assert_eq!(dest.import(medal).imported, 2);
    medal.add_clip(ListedClip { bytes: vec![5u8; 4 * 1024 * 1024 * 2 + 7], ..ListedClip::local("Ember Run", "MedalTVEmberRun20261201120000000.mp4") });
    medal.add_clip(ListedClip::local("Ember Run", "MedalTVEmberRun20261201130000000.mp4"));
    medal.add_clip(ListedClip::local("Ember Run", "MedalTVEmberRun20261201140000000.mp4"));
    medal.add_clip(ListedClip { bytes: Vec::new(), ..ListedClip::local("Ember Run", "MedalTVEmberRun20261201150000000.mp4") });
    medal.write_edit(MIXED_EDITS[1], b"new edit");
    medal.write_edit(MIXED_EDITS[2], b"other container");
    medal.write_index();
}

#[test]
fn the_summary_adds_up_on_every_way_an_import_ends() {
    // A full run and a re-run.
    let (medal, dest) = (FakeMedal::new(), Dest::new());
    mixed(&medal, &dest);
    let full = dest.import(&medal);
    assert_adds_up(&full);
    assert_edits_add_up(&full, &MIXED_EDITS, 1, 0);
    assert_eq!((full.imported, full.already_imported, full.skipped.len()), (4, 2, 2));
    assert_eq!((full.total, full.edits, full.imported_edits), (8, 3, 1));
    let rerun = dest.import(&medal);
    assert_adds_up(&rerun);
    assert_edits_add_up(&rerun, &MIXED_EDITS, 2, 0);

    // A cancel between files (before the first).
    let (medal, dest) = (FakeMedal::new(), Dest::new());
    mixed(&medal, &dest);
    let early = dest.import_with(&medal, &[], &[], Some(1)).unwrap();
    assert!(early.cancelled);
    assert_adds_up(&early);
    assert_edits_add_up(&early, &MIXED_EDITS, 1, 1);
    assert_eq!((early.already_imported, early.skipped.len(), early.not_started, early.imported_edits), (2, 2, 4, 0));

    // A cancel in the middle of the first (large) file.
    let (medal, dest) = (FakeMedal::new(), Dest::new());
    mixed(&medal, &dest);
    let mid = dest.import_with(&medal, &[], &[], Some(2)).unwrap();
    assert!(mid.cancelled);
    assert_adds_up(&mid);
    assert_edits_add_up(&mid, &MIXED_EDITS, 1, 1);
    assert_eq!((mid.imported, mid.already_imported, mid.skipped.len(), mid.not_started), (0, 2, 2, 4));

    // A cancel after the clips, before the new edit.
    let (medal, dest) = (FakeMedal::new(), Dest::new());
    mixed(&medal, &dest);
    let reports_before_edit = 1 + 2 + 3 + 1 + 1; // start; large clip 2 chunks + done; 2 small clips
    let late = dest.import_with(&medal, &[], &[], Some(reports_before_edit + 1)).unwrap();
    assert!(late.cancelled, "{late:?}");
    assert_adds_up(&late);
    assert_edits_add_up(&late, &MIXED_EDITS, 1, 1);
    assert_eq!((late.imported, late.imported_edits, late.not_started), (3, 0, 1), "{late:?}");

    // The drive fills up before the first copy.
    let (medal, dest) = (FakeMedal::new(), Dest::new());
    mixed(&medal, &dest);
    dest.free.set(Some(1 << 40));
    dest.free_later.set(Some(Some(FILE_MARGIN)));
    dest.free_calls.set(0);
    let full_drive = dest.import(&medal);
    assert_adds_up(&full_drive);
    assert_edits_add_up(&full_drive, &MIXED_EDITS, 1, 0);
    assert_eq!((full_drive.failed.len(), full_drive.already_imported, full_drive.skipped.len()), (4, 2, 2));
}

#[test]
fn a_crash_inside_the_import_ends_it_with_a_summary_and_normal_priority() {
    let (medal, dest) = (FakeMedal::new(), Dest::new());
    ember(&medal);
    medal.add_clip(ListedClip::local("Ember Run", "MedalTVEmberRun20261201120000000.mp4"));
    medal.add_clip(ListedClip { bytes: b"PANIC".to_vec(), ..ListedClip::local("Ember Run", "MedalTVEmberRun20261201130000000.mp4") });
    medal.add_clip(ListedClip::local("Ember Run", "MedalTVEmberRun20261201140000000.mp4"));
    medal.write_edit("MedalTVEmberRun20261201150000000.mp4", b"edit");
    medal.write_index();
    dest.recording.set(true);
    let s = dest.import(&medal);
    assert_adds_up(&s);
    assert_edits_add_up(&s, &["MedalTVEmberRun20261201150000000.mp4"], 0, 1);
    assert_eq!((s.imported, s.failed.len(), s.not_started, s.edits), (1, 1, 2, 1), "{s:?}");
    assert_eq!(s.failed[0].reason, INTERNAL_REASON);
    assert_eq!(dest.backgrounds.borrow().last(), Some(&false), "priority back to normal");
    assert!(dest.files().iter().all(|f| !f.contains(".tmp")), "{:?}", dest.files());
}

#[test]
fn medal_file_names_with_other_alphabets_import() {
    let (medal, dest) = (FakeMedal::new(), Dest::new());
    // No list: the date comes from the file name, which here has none.
    medal.write_file("Clips/Ember Run/MedalTV星庭のクリップ.mp4", b"video");
    medal.write_file("Clips/Ember Run/MedalTVÉtéàÀ20261201120000000.mp4", b"video");
    let s = dest.import(&medal);
    assert_eq!(s.imported, 2, "{s:?}");
}

#[test]
fn a_long_title_is_shortened_to_fit_before_anything_is_copied() {
    let (medal, dest) = (FakeMedal::new(), Dest::new());
    ember(&medal);
    let long: &'static str = Box::leak("A very long title ".repeat(20).into_boxed_str());
    medal.add_clip(ListedClip { title: long, ..ListedClip::local("Ember Run", "MedalTVEmberRun20261201120000000.mp4") });
    medal.write_index();
    let s = dest.import(&medal);
    assert_eq!(s.imported, 1, "{s:?}");
    let clip = &dest.library.list_clips().unwrap()[0];
    assert!(clip.path.as_os_str().len() <= MAX_DEST_PATH, "{}", clip.path.display());
    assert!(clip.name.starts_with("A very long title"));
}

#[test]
fn a_game_folder_too_deep_for_any_name_is_skipped_without_a_copy() {
    let (medal, dest) = (FakeMedal::new(), Dest::new());
    ember(&medal);
    medal.add_clip(ListedClip::local("Ember Run", "MedalTVEmberRun20261201120000000.mp4"));
    medal.write_index();
    let found = discover::discover(medal.folder(), Some(medal.appdata()), Duration::ZERO).unwrap();
    let deep = dest.clips.join("x".repeat(MAX_DEST_PATH));
    let free = |_: &Path| Some(1u64 << 40);
    let env = Environment { library: &dest.library, clips_dir: &deep, free_space: &free, now: later() };
    let s = run(&found, &env, Run {
        media: &dest.media,
        installed: &[],
        search: &mut |_| None,
        fetch_artwork: &|_| {},
        cancelled: &|| false,
        progress: &mut |_| {},
        library_gate: &dest.gate,
        recording: &|| false,
        background: &|_| {},
        changed: &|| {},
    })
    .unwrap();
    assert_eq!(s.skipped.len(), 1);
    assert_eq!(s.skipped[0].reason, LONG_PATH_REASON);
    assert!(dest.media.probed.borrow().is_empty(), "nothing was copied or probed");
}

#[test]
fn a_library_row_whose_file_is_gone_does_not_block_the_name() {
    let (medal, dest) = (FakeMedal::new(), Dest::new());
    ember(&medal);
    medal.add_clip(ListedClip { title: "Taken", ..ListedClip::local("Ember Run", "MedalTVEmberRun20261201120000000.mp4") });
    medal.write_index();
    // A clip row at the name the import wants, its file deleted outside Overworld.
    let stale = dest.clips.join("Ember Run").join("Taken.mp4");
    fs::create_dir_all(stale.parent().unwrap()).unwrap();
    fs::write(&stale, b"x").unwrap();
    dest.library.rescan(&dest.clips, |_| Some(1000)).unwrap();
    fs::remove_file(&stale).unwrap();
    let s = dest.import(&medal);
    assert_eq!(s.imported, 1, "{s:?}");
    assert!(dest.library.list_clips().unwrap().iter().any(|c| c.name == "Taken (2)"));
}

#[test]
fn a_source_that_cannot_be_read_says_so() {
    let (medal, dest) = (FakeMedal::new(), Dest::new());
    ember(&medal);
    let gone = medal.add_clip(ListedClip::local("Ember Run", "MedalTVEmberRun20261201120000000.mp4"));
    medal.write_index();
    let found = discover::discover(medal.folder(), Some(medal.appdata()), Duration::ZERO).unwrap();
    fs::remove_file(medal.clip_path(&gone)).unwrap();
    let free = |_: &Path| Some(1u64 << 40);
    let env = Environment { library: &dest.library, clips_dir: &dest.clips, free_space: &free, now: later() };
    let s = run(&found, &env, Run {
        media: &dest.media,
        installed: &[],
        search: &mut |_| None,
        fetch_artwork: &|_| {},
        cancelled: &|| false,
        progress: &mut |_| {},
        library_gate: &dest.gate,
        recording: &|| false,
        background: &|_| {},
        changed: &|| {},
    })
    .unwrap();
    assert_eq!(s.skipped.len(), 1);
    assert!(s.skipped[0].reason.starts_with("It could not be read"), "{}", s.skipped[0].reason);
}

#[test]
fn an_old_file_is_not_in_use_whatever_its_time_or_listed_size() {
    let (medal, dest) = (FakeMedal::new(), Dest::new());
    ember(&medal);
    let wrong_size = medal.add_clip(ListedClip::local("Ember Run", "MedalTVEmberRun20261201120000000.mp4"));
    let future = medal.add_clip(ListedClip::local("Ember Run", "MedalTVEmberRun20261201130000000.mp4"));
    medal.write_index();
    // The list says another size; the file is old (not being written).
    fs::write(medal.clip_path(&wrong_size), b"a different length of video").unwrap();
    // A file time an hour ahead (clock skew).
    let ahead = SystemTime::now() + Duration::from_secs(7200 + 3600);
    fs::File::options().write(true).open(medal.clip_path(&future)).unwrap().set_modified(ahead).unwrap();
    let s = dest.import(&medal);
    assert_eq!(s.imported, 2, "{s:?}");
}

#[test]
fn a_copy_left_by_a_crash_before_it_was_recorded_is_taken_over_not_copied_again() {
    let (medal, dest) = (FakeMedal::new(), Dest::new());
    ember(&medal);
    let clip = medal.add_clip(ListedClip { title: "Saved", ..ListedClip::local("Ember Run", "MedalTVEmberRun20261201120000000.mp4") });
    medal.write_index();
    // What a crash between the rename and the database leaves: the copy, with the source's
    // time, at the clip's name; a rescan then listed it as an ordinary clip.
    let left = dest.clips.join("Ember Run").join("Saved.mp4");
    fs::create_dir_all(left.parent().unwrap()).unwrap();
    fs::copy(medal.clip_path(&clip), &left).unwrap();
    let time = fs::metadata(medal.clip_path(&clip)).unwrap().modified().unwrap();
    fs::File::options().write(true).open(&left).unwrap().set_modified(time).unwrap();
    dest.library.rescan(&dest.clips, |_| Some(1000)).unwrap();

    let s = dest.import(&medal);
    assert_eq!((s.imported, s.failed.len()), (1, 0), "{s:?}");
    let clips = dest.library.list_clips().unwrap();
    assert_eq!(clips.len(), 1, "no second copy");
    assert_eq!(clips[0].origin, Some(ClipOrigin::Medal));
    assert_eq!(dest.files().iter().filter(|f| f.ends_with(".mp4")).count(), 1);
    assert_eq!(dest.import(&medal).already_imported, 1);
}

#[test]
fn a_failing_library_check_fails_the_name_search_at_once_instead_of_spinning() {
    let dir = tempfile::tempdir().unwrap();
    let calls = Cell::new(0u32);
    let failing = |_: &Path| -> Result<bool> {
        calls.set(calls.get() + 1);
        Err(AppError::Io(std::io::Error::other("disk I/O error")))
    };
    let err = free_dest(dir.path(), "Ember Run 2026-12-01 12-00-00", failing).unwrap_err();
    assert!(err.to_string().contains("disk I/O error"), "{err}");
    assert_eq!(calls.get(), 1, "the search stops at the first failed check");

    // A working check: a name a row holds (file gone) and a name a file holds are both taken.
    fs::write(dir.path().join("Clip.mp4"), b"x").unwrap();
    let row = dir.path().join("Clip (2).mp4");
    let found = free_dest(dir.path(), "Clip", |p| Ok(p == row)).unwrap();
    assert_eq!(found, dir.path().join("Clip (3).mp4"));
}

#[test]
fn edits_go_in_under_the_game_each_step_finds() {
    let (medal, dest) = (FakeMedal::new(), Dest::new());
    medal.add_game("cat-2", "Moss Lantern", None);
    medal.add_game("cat-4", "Ember Run", None);
    // A game folder Medal's list does not name.
    medal.write_file("Clips/Sky Harbor/MedalTVSkyHarbor20261201120000000.mp4", b"clip");
    // 1: Medal's list names the game (the file name says another).
    medal.add_clip(ListedClip { title: "Best bits", category: "cat-2", ..ListedClip::edit("MedalTVEmberRun20261201110000000.mp4") });
    medal.write_index();
    // 2: games already known: Medal's game list, a Clips folder, the library, an installed game
    // (a trim edit's name).
    medal.write_edit("MedalTVEmberRun20261201120000000.mp4", b"edit 2a");
    medal.write_edit("MedalTVSkyHarbor20261201120000000.mp4", b"edit 2b");
    medal.write_edit("MedalTVCinderPath20261201120000000.mp4", b"edit 2c");
    medal.write_edit("MedalTVPaleTide20261201120000-1796126400-tr-edit.mp4", b"edit 2d");
    // 3: split into words and found in the store.
    medal.write_edit("MedalTVXYZQuest20261201120000000.mp4", b"edit 3");
    // 4: found nowhere; no game name at all.
    medal.write_edit("MedalTVNoSuchGame20261201120000000.mp4", b"edit 4a");
    medal.write_edit("MedalTV20261201120000000.mp4", b"edit 4b");
    // The library already has "Cinder Path".
    let mine = dest.clips.join("Cinder Path").join("mine.mp4");
    fs::create_dir_all(mine.parent().unwrap()).unwrap();
    fs::write(&mine, b"mine").unwrap();
    dest.library.rescan(&dest.clips, |_| Some(1000)).unwrap();
    let installed = [Game {
        id: "epic:pale".into(),
        name: "Pale Tide".into(),
        install_dir: PathBuf::from(r"C:\Games\Pale"),
        source: crate::types::GameSource::Epic,
        steam_app_id: None,
    }];

    let s = dest.import_with(&medal, &installed, &[("XYZ Quest", 99)], None).unwrap();
    assert_adds_up(&s);
    assert_eq!((s.imported, s.total, s.edits, s.imported_edits), (9, 9, 8, 8), "{s:?}");

    let clips = dest.library.list_clips().unwrap();
    let game_of = |bytes: &[u8]| {
        let c = clips.iter().find(|c| fs::read(&c.path).unwrap() == bytes).unwrap_or_else(|| panic!("{bytes:?}"));
        assert_eq!(c.origin, Some(ClipOrigin::Medal));
        (c.game_id.clone(), c.game_name.clone())
    };
    let pair = |id: &str, name: &str| (id.to_string(), name.to_string());
    let listed = clips.iter().find(|c| c.name == "Best bits").expect("Medal's title");
    assert_eq!((listed.game_name.as_str(), listed.created_at), ("Moss Lantern", CREATED));
    assert_eq!(game_of(b"edit 2a"), pair("folder:ember run", "Ember Run"));
    assert_eq!(game_of(b"edit 2b"), game_of(b"clip"), "the same game as the folder's clips");
    assert_eq!(game_of(b"edit 2b"), pair("folder:sky harbor", "Sky Harbor"));
    assert_eq!(game_of(b"edit 2c"), pair("folder:cinder path", "Cinder Path"));
    assert_eq!(game_of(b"edit 2d"), pair("epic:pale", "Pale Tide"));
    assert_eq!(game_of(b"edit 3"), pair("steam:99", "XYZ Quest"));
    assert_eq!(game_of(b"edit 4a"), pair("folder:medal edits", "Medal edits"));
    assert_eq!(game_of(b"edit 4b"), pair("folder:medal edits", "Medal edits"));

    // An unlisted edit: Overworld's usual name, dated by its file (not its name).
    let fallback = clips.iter().find(|c| fs::read(&c.path).unwrap() == b"edit 4a").unwrap();
    assert!(fallback.path.starts_with(dest.clips.join("Medal edits")), "{}", fallback.path.display());
    let file_time = copy::unix_seconds(fs::metadata(medal.folder().join("Edits").join("MedalTVNoSuchGame20261201120000000.mp4")).unwrap().modified().ok());
    assert_eq!(fallback.created_at, file_time);
    assert!(fallback.name.starts_with("Medal edits 20"), "{}", fallback.name);

    let mut searched = dest.searched.borrow().clone();
    searched.sort();
    assert_eq!(searched, ["Ember Run", "Moss Lantern", "No Such Game", "Sky Harbor", "XYZ Quest"], "no search for known or nameless games");
    let mut art = dest.artwork.borrow().clone();
    art.sort();
    assert_eq!(art, ["epic:pale", "folder:cinder path", "steam:99"], "no artwork for Medal's names or Medal edits");
}

#[test]
fn edits_are_counted_on_their_own_line_and_other_containers_are_skipped_with_a_reason() {
    let (medal, dest) = (FakeMedal::new(), Dest::new());
    ember(&medal);
    medal.add_clip(ListedClip::local("Ember Run", "MedalTVEmberRun20261201120000000.mp4"));
    medal.write_index();
    medal.write_edit("MedalTVEmberRun20261201130000000.mp4", b"edit");
    medal.write_edit("MedalTVEmberRun20261201140000000.mkv", b"edit mkv");
    medal.write_edit("MedalTVEmberRun20261201150000000.mp4", b"");

    let p = dest.preview(&medal);
    assert_eq!((p.clips, p.edits, p.new_clips, p.new_edits, p.games), (4, 3, 2, 1, 1), "{p:?}");
    assert_eq!(
        p.skipped,
        [
            ImportIssue { file: "MedalTVEmberRun20261201140000000.mkv".into(), reason: CONTAINER_REASON.into() },
            ImportIssue { file: "MedalTVEmberRun20261201150000000.mp4".into(), reason: EMPTY_REASON.into() },
        ]
    );
    let s = dest.import(&medal);
    assert_adds_up(&s);
    assert_eq!((s.imported, s.imported_edits, s.edits, s.total, s.skipped.len()), (2, 1, 3, 4, 2));
    assert_eq!(dest.library.list_clips().unwrap().iter().filter(|c| c.game_name == "Ember Run").count(), 2, "the edit joins its game");

    let again = dest.preview(&medal);
    assert_eq!((again.new_clips, again.new_edits, again.already_imported, again.edits), (0, 0, 2, 3));
    let s = dest.import(&medal);
    assert_eq!((s.imported, s.imported_edits, s.already_imported, s.edits), (0, 0, 2, 3));
}

#[test]
fn a_second_import_copies_no_edit_again_even_ones_deleted_in_overworld() {
    let (medal, dest) = (FakeMedal::new(), Dest::new());
    ember(&medal);
    medal.add_clip(ListedClip { category: "cat-2", ..ListedClip::edit("MedalTVMossLantern20261201120000000.mp4") });
    medal.write_index();
    medal.write_edit("MedalTVQuietValley20261201120000000.mp4", b"unlisted edit");
    assert_eq!(dest.import(&medal).imported_edits, 2);
    for clip in dest.library.list_clips().unwrap() {
        dest.library.delete_clip_with(clip.id, |p| Ok(fs::remove_file(p)?)).unwrap();
    }
    let again = dest.import(&medal);
    assert_eq!((again.imported, again.already_imported, again.edits), (0, 2, 2));
    assert!(dest.library.list_clips().unwrap().is_empty());
    // Without Medal's list (unreadable) the files are still recognised.
    medal.write_clips_raw(b"garbage");
    let blind = dest.import(&medal);
    assert_eq!((blind.imported, blind.already_imported), (0, 2));
}

#[test]
fn an_edit_of_a_game_medal_lists_under_another_name_joins_that_games_clips() {
    // Medal's list names the game "Cinder Path" with the other name "Ember Run"; its clips lie
    // in a folder named after the other name, and so are its edits' file names.
    let (medal, dest) = (FakeMedal::new(), Dest::new());
    medal.add_game("cat-5", "Cinder Path", Some("Ember Run"));
    medal.add_clip(ListedClip { category: "cat-5", ..ListedClip::local("Ember Run", "MedalTVEmberRun20261201120000000.mp4") });
    medal.write_index();
    medal.write_edit("MedalTVEmberRun20261201130000000.mp4", b"edit");
    let p = dest.preview(&medal);
    assert_eq!((p.new_clips, p.games), (2, 1), "{p:?}");
    let s = dest.import(&medal);
    assert_eq!((s.imported, s.imported_edits), (2, 1), "{s:?}");
    let clips = dest.library.list_clips().unwrap();
    assert!(clips.iter().all(|c| c.game_id == clips[0].game_id), "{clips:?}");
    assert_eq!(*dest.searched.borrow(), ["Cinder Path", "Ember Run"], "one game, looked up once");
}

#[test]
fn edits_the_preview_cannot_place_count_as_one_game_like_the_import_makes_them() {
    let (medal, dest) = (FakeMedal::new(), Dest::new());
    for name in ["MedalTVAmberCove20261201120000000.mp4", "MedalTVBirchHollow20261201120000000.mp4", "MedalTV20261201120000000.mp4"] {
        medal.write_edit(name, name.as_bytes());
    }
    assert_eq!(dest.preview(&medal).games, 1);
    let s = dest.import(&medal);
    assert_eq!(s.imported_edits, 3);
    assert!(dest.library.list_clips().unwrap().iter().all(|c| c.game_id == "folder:medal edits"));
}

#[test]
fn two_entries_of_medals_list_tie_and_a_split_name_is_looked_up_once_with_the_same_medal_name() {
    // Medal's list has two games that squash alike: an edit of that name is a tie (step 3);
    // its split name is the name of a listed clip's game: one store lookup serves both.
    let (medal, dest) = (FakeMedal::new(), Dest::new());
    medal.add_game("cat-1", "Pale Tide", None);
    medal.add_game("cat-2", "Pale-Tide", None);
    medal.add_clip(ListedClip::local("Pale Tide", "MedalTVPaleTide20261201120000000.mp4"));
    medal.write_index();
    medal.write_edit("MedalTVPaleTide20261201130000000.mp4", b"edit");
    let s = dest.import_with(&medal, &[], &[("Pale Tide", 55)], None).unwrap();
    assert_eq!((s.imported, s.imported_edits), (2, 1), "{s:?}");
    assert_eq!(*dest.searched.borrow(), ["Pale Tide"]);
    assert!(dest.library.list_clips().unwrap().iter().all(|c| c.game_id == "steam:55"));
}
