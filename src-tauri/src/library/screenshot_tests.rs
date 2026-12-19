//! Screenshots in the library: schema 5, rows, rescans, moves, games, deletes, thumbnails.

use std::fs;
use std::path::{Path, PathBuf};

use rusqlite::Connection;

use super::backfill::{
    fill_screenshot_thumbnails, fill_screenshot_thumbnails_timed, Tries, LARGE_SHOT_BYTES, MAX_TRIES, SHOT_BATCH,
    SHOT_BATCH_INTERVAL, SHOT_MIN_GAP,
};
use super::db::{SCHEMA_V1_FOR_TESTS, SCHEMA_V2_FOR_TESTS, SCHEMA_V3_FOR_TESTS, SCHEMA_V4_FOR_TESTS};
use super::screenshots::{created_at_from_name, png_size, NewScreenshot};
use super::{Library, NewClip};
use crate::error::AppError;
use crate::types::{ClipDeleteOutcome, DeleteSkipReason, GameCount, GameDeleteResult, Screenshot, ScreenshotDeleteOutcome};

/// Invented games.
const GAME: &str = "Ember Run";
const GAME_ID: &str = "test:ember-run";
const OTHER: &str = "Moss Hollow";
const OTHER_ID: &str = "test:moss-hollow";

/// A real PNG of `w` x `h` pixels.
pub(crate) fn png(w: u32, h: u32) -> Vec<u8> {
    let picture = image::RgbImage::from_fn(w, h, |x, y| image::Rgb([(x % 256) as u8, (y % 256) as u8, 128]));
    let mut bytes = Vec::new();
    picture
        .write_to(&mut std::io::Cursor::new(&mut bytes), image::ImageFormat::Png)
        .unwrap();
    bytes
}

/// Writes `<dir>\<game>\Screenshots\<stem>.png` (`w` x `h`).
fn shot_file(dir: &Path, game: &str, stem: &str, w: u32, h: u32) -> PathBuf {
    let folder = dir.join(game).join("Screenshots");
    fs::create_dir_all(&folder).unwrap();
    let path = folder.join(format!("{stem}.png"));
    fs::write(&path, png(w, h)).unwrap();
    path
}

/// A saved screenshot of [`GAME`] (its file written).
fn new_shot(dir: &Path, stem: &str, created_at: i64) -> NewScreenshot {
    let path = shot_file(dir, GAME, stem, 4, 3);
    NewScreenshot {
        size_bytes: fs::metadata(&path).unwrap().len() as i64,
        path,
        game_id: GAME_ID.into(),
        game_name: GAME.into(),
        created_at,
        width: 4,
        height: 3,
    }
}

fn new_clip(dir: &Path, game: &str, game_id: &str, stem: &str) -> NewClip {
    let folder = dir.join(game);
    fs::create_dir_all(&folder).unwrap();
    let path = folder.join(format!("{stem}.mp4"));
    fs::write(&path, b"video").unwrap();
    NewClip {
        path,
        game_id: game_id.into(),
        game_name: game.into(),
        name: stem.into(),
        created_at: 1,
        duration_ms: 1000,
        size_bytes: 5,
        thumbnail_path: None,
        tracks: vec![],
    }
}

fn remove(path: &Path) -> crate::error::Result<()> {
    fs::remove_file(path)?;
    Ok(())
}

fn names(lib: &Library) -> Vec<String> {
    lib.list_screenshots().unwrap().into_iter().map(|s| s.name).collect()
}

fn local_unix(y: i32, mo: u32, d: u32, h: u32, mi: u32, s: u32) -> i64 {
    use chrono::TimeZone;
    let naive = chrono::NaiveDate::from_ymd_opt(y, mo, d).unwrap().and_hms_opt(h, mi, s).unwrap();
    chrono::Local.from_local_datetime(&naive).earliest().unwrap().timestamp()
}

// ---- schema ----

#[test]
fn a_version_4_library_gets_the_screenshots_table_and_keeps_its_clips() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("library.db");
    {
        let conn = Connection::open(&db).unwrap();
        for schema in [SCHEMA_V1_FOR_TESTS, SCHEMA_V2_FOR_TESTS, SCHEMA_V3_FOR_TESTS, SCHEMA_V4_FOR_TESTS] {
            conn.execute_batch(schema).unwrap();
        }
        conn.pragma_update(None, "user_version", 4).unwrap();
        conn.execute("INSERT INTO games (id, name, position) VALUES ('test:ember-run', 'Ember Run', 0)", []).unwrap();
        conn.execute(
            "INSERT INTO clips (path, game_id, name, created_at, duration_ms, size_bytes, favourite) \
             VALUES ('C:\\Clips\\Ember Run\\a.mp4', 'test:ember-run', 'a', 5, 1000, 10, 1)",
            [],
        )
        .unwrap();
    }
    let lib = Library::open(&db).unwrap();
    let version: i64 = lib.conn().pragma_query_value(None, "user_version", |r| r.get(0)).unwrap();
    assert_eq!(version, 5);
    let clips = lib.list_clips().unwrap();
    assert_eq!(clips.len(), 1);
    assert!(clips[0].favourite);
    assert!(lib.list_screenshots().unwrap().is_empty());
    assert_eq!(
        lib.list_games().unwrap(),
        vec![GameCount { game_id: GAME_ID.into(), game_name: GAME.into(), clips: 1, screenshots: 0 }]
    );
    // Opening again runs nothing twice.
    drop(lib);
    let again = Library::open(&db).unwrap();
    assert_eq!(again.list_clips().unwrap().len(), 1);
}

// ---- rows ----

#[test]
fn a_saved_screenshot_is_listed_newest_first_with_its_game() {
    let dir = tempfile::tempdir().unwrap();
    let lib = Library::open_in_memory().unwrap();
    let old = lib.add_screenshot(new_shot(dir.path(), "old", 100)).unwrap();
    let new = lib.add_screenshot(new_shot(dir.path(), "new", 200)).unwrap();
    assert_eq!(new.name, "new");
    assert_eq!(new.game_id, GAME_ID);
    assert_eq!(new.game_name, GAME);
    assert_eq!((new.width, new.height), (4, 3));
    assert_eq!(new.thumbnail_path, None);
    assert!(!new.favourite);
    assert_eq!(lib.list_screenshots().unwrap(), vec![new.clone(), old.clone()]);
    assert_eq!(lib.get_screenshot(old.id).unwrap(), old);
    assert!(matches!(lib.get_screenshot(999), Err(AppError::InvalidInput(_))));
    // Not a clip.
    assert!(lib.list_clips().unwrap().is_empty());
}

#[test]
fn a_screenshot_a_rescan_found_first_is_the_saved_ones_row_with_the_saved_game() {
    let dir = tempfile::tempdir().unwrap();
    let lib = Library::open_in_memory().unwrap();
    let shot = new_shot(dir.path(), "Ember Run 2026-12-14 09-05-03", 100);
    assert!(lib.rescan(dir.path(), |_| None).unwrap());
    let found = lib.list_screenshots().unwrap();
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].game_id, "folder:ember run");
    lib.set_screenshot_favourite(found[0].id, true).unwrap();
    let saved = lib.add_screenshot(shot).unwrap();
    assert_eq!(saved.id, found[0].id);
    assert_eq!(saved.game_id, GAME_ID);
    assert!(saved.favourite, "kept");
    assert_eq!(lib.list_screenshots().unwrap().len(), 1);
}

#[test]
fn games_with_screenshots_only_are_listed_with_both_counts() {
    let dir = tempfile::tempdir().unwrap();
    let lib = Library::open_in_memory().unwrap();
    lib.add_clip(new_clip(dir.path(), GAME, GAME_ID, "a")).unwrap();
    lib.add_screenshot(new_shot(dir.path(), "s1", 1)).unwrap();
    lib.add_screenshot(new_shot(dir.path(), "s2", 2)).unwrap();
    let path = shot_file(dir.path(), OTHER, "only", 2, 2);
    let only = lib
        .add_screenshot(NewScreenshot {
            path,
            game_id: OTHER_ID.into(),
            game_name: OTHER.into(),
            created_at: 3,
            size_bytes: 1,
            width: 2,
            height: 2,
        })
        .unwrap();
    // A game whose last clip went is not listed.
    let gone = lib.add_clip(new_clip(dir.path(), "Tin Comet", "test:tin-comet", "t")).unwrap();
    lib.delete_clip_with(gone.id, remove).unwrap();
    assert_eq!(
        lib.list_games().unwrap(),
        vec![
            GameCount { game_id: GAME_ID.into(), game_name: GAME.into(), clips: 1, screenshots: 2 },
            GameCount { game_id: OTHER_ID.into(), game_name: OTHER.into(), clips: 0, screenshots: 1 },
        ]
    );
    // Its last screenshot gone, the game goes too.
    lib.delete_screenshot_with(only.id, remove).unwrap();
    let games: Vec<String> = lib.list_games().unwrap().into_iter().map(|g| g.game_name).collect();
    assert_eq!(games, [GAME]);
}

#[test]
fn rename_works_like_a_clips_rename() {
    let dir = tempfile::tempdir().unwrap();
    let lib = Library::open_in_memory().unwrap();
    let thumb = dir.path().join("t.jpg");
    fs::write(&thumb, b"jpg").unwrap();
    let a = lib.add_screenshot(new_shot(dir.path(), "a", 1)).unwrap();
    assert!(lib.set_screenshot_thumbnail(a.id, &a.path, &thumb).unwrap());
    lib.add_screenshot(new_shot(dir.path(), "Best run", 2)).unwrap();

    let renamed = lib.rename_screenshot(a.id, "Best: run?").unwrap();
    let folder = dir.path().join(GAME).join("Screenshots");
    assert_eq!(renamed.name, "Best run (2)", "sanitized, and numbered since taken");
    assert_eq!(renamed.path, folder.join("Best run (2).png"));
    assert!(renamed.path.exists() && !a.path.exists());
    assert_eq!(renamed.thumbnail_path, Some(thumb.clone()), "the thumbnail stays with it");
    assert_eq!(lib.get_screenshot(a.id).unwrap(), renamed);

    // Its own name: nothing changes.
    assert_eq!(lib.rename_screenshot(a.id, "Best run (2)").unwrap(), renamed);

    // A missing file fails and the row stays.
    fs::remove_file(&renamed.path).unwrap();
    assert!(lib.rename_screenshot(a.id, "x").is_err());
    assert_eq!(lib.get_screenshot(a.id).unwrap(), renamed);
    assert!(matches!(lib.rename_screenshot(999, "x"), Err(AppError::InvalidInput(_))));
}

#[test]
fn a_name_of_only_forbidden_characters_becomes_screenshot_not_clip() {
    let dir = tempfile::tempdir().unwrap();
    let lib = Library::open_in_memory().unwrap();
    let a = lib.add_screenshot(new_shot(dir.path(), "a", 1)).unwrap();
    let renamed = lib.rename_screenshot(a.id, "***").unwrap();
    assert_eq!(renamed.name, "Screenshot");
    assert_eq!(renamed.path, dir.path().join(GAME).join("Screenshots").join("Screenshot.png"));
    assert!(renamed.path.exists());
}

#[test]
fn favourite_is_set_and_unset() {
    let dir = tempfile::tempdir().unwrap();
    let lib = Library::open_in_memory().unwrap();
    let a = lib.add_screenshot(new_shot(dir.path(), "a", 1)).unwrap();
    assert!(lib.set_screenshot_favourite(a.id, true).unwrap().favourite);
    assert!(lib.get_screenshot(a.id).unwrap().favourite);
    assert!(!lib.set_screenshot_favourite(a.id, false).unwrap().favourite);
    assert!(matches!(lib.set_screenshot_favourite(999, true), Err(AppError::InvalidInput(_))));
}

// ---- delete ----

#[test]
fn delete_removes_file_row_and_thumbnail() {
    let dir = tempfile::tempdir().unwrap();
    let lib = Library::open_in_memory().unwrap();
    let thumb = dir.path().join("t.jpg");
    fs::write(&thumb, b"jpg").unwrap();
    let a = lib.add_screenshot(new_shot(dir.path(), "a", 1)).unwrap();
    lib.set_screenshot_thumbnail(a.id, &a.path, &thumb).unwrap();
    lib.delete_screenshot_with(a.id, remove).unwrap();
    assert!(!a.path.exists() && !thumb.exists());
    assert!(lib.list_screenshots().unwrap().is_empty());
}

#[test]
fn delete_of_a_file_already_gone_removes_the_row_and_a_refused_one_keeps_everything() {
    let dir = tempfile::tempdir().unwrap();
    let lib = Library::open_in_memory().unwrap();
    let gone = lib.add_screenshot(new_shot(dir.path(), "gone", 1)).unwrap();
    fs::remove_file(&gone.path).unwrap();
    lib.delete_screenshot_with(gone.id, |_| panic!("no file to remove")).unwrap();

    let thumb = dir.path().join("t.jpg");
    fs::write(&thumb, b"jpg").unwrap();
    let locked = lib.add_screenshot(new_shot(dir.path(), "locked", 2)).unwrap();
    lib.set_screenshot_thumbnail(locked.id, &locked.path, &thumb).unwrap();
    let refused = lib.delete_screenshot_with(locked.id, |_| Err(AppError::Io(std::io::Error::other("in use"))));
    assert!(refused.is_err());
    assert!(locked.path.exists() && thumb.exists());
    assert_eq!(names(&lib), ["locked"]);
}

fn deleted(id: i64) -> ScreenshotDeleteOutcome {
    ScreenshotDeleteOutcome { screenshot_id: id, deleted: true, reason: None, detail: None }
}

fn skipped(id: i64, reason: DeleteSkipReason) -> ScreenshotDeleteOutcome {
    ScreenshotDeleteOutcome { screenshot_id: id, deleted: false, reason: Some(reason), detail: None }
}

#[test]
fn several_are_deleted_with_an_outcome_each_marked_as_screenshots() {
    let dir = tempfile::tempdir().unwrap();
    let lib = Library::open_in_memory().unwrap();
    let a = lib.add_screenshot(new_shot(dir.path(), "a", 1)).unwrap();
    let b = lib.add_screenshot(new_shot(dir.path(), "b", 2)).unwrap();
    let kept = lib.add_screenshot(new_shot(dir.path(), "kept", 3)).unwrap();
    let locked = lib.add_screenshot(new_shot(dir.path(), "locked", 4)).unwrap();
    let outcomes = lib.delete_screenshots_by(
        &[a.id, b.id, a.id, 999, kept.id, locked.id],
        |s: &Screenshot| (s.name == "kept").then_some(DeleteSkipReason::Favourite),
        |id| {
            if id == locked.id {
                Err(AppError::Io(std::io::Error::other("in use by another program")))
            } else {
                lib.delete_screenshot_with(id, remove)
            }
        },
    );
    assert_eq!(
        outcomes,
        vec![
            deleted(a.id),
            deleted(b.id),
            skipped(999, DeleteSkipReason::NotFound),
            skipped(kept.id, DeleteSkipReason::Favourite),
            ScreenshotDeleteOutcome {
                screenshot_id: locked.id,
                deleted: false,
                reason: Some(DeleteSkipReason::NotRemoved),
                detail: Some("in use by another program".into()),
            },
        ]
    );
    assert_eq!(names(&lib), ["locked", "kept"]);
}

#[test]
fn the_outcomes_on_the_wire() {
    assert_eq!(
        serde_json::to_value(deleted(7)).unwrap(),
        serde_json::json!({ "screenshotId": 7, "deleted": true, "reason": null, "detail": null })
    );
    let clip = ClipDeleteOutcome { clip_id: 3, deleted: false, reason: Some(DeleteSkipReason::Favourite), detail: None };
    // A game's "Delete all" asked with screenshot ids: both kinds apart.
    let both = GameDeleteResult::Both { clips: vec![clip.clone()], screenshots: vec![deleted(7)] };
    assert_eq!(
        serde_json::to_value(both).unwrap(),
        serde_json::json!({
            "clips": [{ "clipId": 3, "deleted": false, "reason": "favourite", "detail": null }],
            "screenshots": [{ "screenshotId": 7, "deleted": true, "reason": null, "detail": null }],
        })
    );
    // Asked without (the UI before screenshots): the plain list of before.
    assert_eq!(
        serde_json::to_value(GameDeleteResult::Clips(vec![clip])).unwrap(),
        serde_json::json!([{ "clipId": 3, "deleted": false, "reason": "favourite", "detail": null }])
    );
}

// ---- rescan ----

#[test]
fn a_rescan_imports_the_pngs_of_screenshots_folders_and_nothing_else() {
    let dir = tempfile::tempdir().unwrap();
    let lib = Library::open_in_memory().unwrap();
    lib.add_clip(new_clip(dir.path(), GAME, GAME_ID, "clip")).unwrap();
    let named = shot_file(dir.path(), GAME, "Ember Run 2026-12-14 09-05-03 (2)", 16, 9);
    let plain = shot_file(dir.path(), OTHER, "holiday", 3, 2);
    let shots = dir.path().join(GAME).join("Screenshots");
    fs::write(shots.join("notes.txt"), b"x").unwrap();
    fs::write(shots.join("odd.mp4"), b"x").unwrap();
    fs::create_dir_all(shots.join("deeper")).unwrap();
    fs::write(shots.join("deeper").join("deep.png"), png(1, 1)).unwrap();
    fs::write(dir.path().join(GAME).join("loose.png"), png(1, 1)).unwrap();
    // Not a picture after all: imported, with no size (its thumbnail fails later).
    fs::write(shots.join("broken.png"), b"not a png").unwrap();

    assert!(lib.rescan(dir.path(), |_| Some(1000)).unwrap());

    let list = lib.list_screenshots().unwrap();
    let by_name = |n: &str| list.iter().find(|s| s.name == n).unwrap().clone();
    assert_eq!(list.len(), 3, "{list:?}");
    let a = by_name("Ember Run 2026-12-14 09-05-03 (2)");
    assert_eq!(a.path, named);
    assert_eq!(a.game_id, GAME_ID, "the game of the folder's clips");
    assert_eq!(a.created_at, local_unix(2026, 12, 14, 9, 5, 3), "from the file name");
    assert_eq!((a.width, a.height), (16, 9));
    assert_eq!(a.size_bytes, fs::metadata(&named).unwrap().len() as i64);
    let b = by_name("holiday");
    assert_eq!(b.game_id, "folder:moss hollow");
    assert_eq!(b.game_name, OTHER);
    let modified = fs::metadata(&plain).unwrap().modified().unwrap();
    assert_eq!(b.created_at, chrono::DateTime::<chrono::Utc>::from(modified).timestamp(), "the file's time");
    assert_eq!((by_name("broken").width, by_name("broken").height), (0, 0));
    // No clip came of any of it.
    assert_eq!(lib.list_clips().unwrap().len(), 1);
    // Nothing new the second time.
    assert!(!lib.rescan(dir.path(), |_| Some(1000)).unwrap());
}

#[test]
fn a_rescan_drops_the_rows_and_thumbnails_of_screenshots_gone_from_disk() {
    let dir = tempfile::tempdir().unwrap();
    let lib = Library::open_in_memory().unwrap();
    let thumb = dir.path().join("t.jpg");
    fs::write(&thumb, b"jpg").unwrap();
    let gone = lib.add_screenshot(new_shot(dir.path(), "gone", 1)).unwrap();
    lib.set_screenshot_thumbnail(gone.id, &gone.path, &thumb).unwrap();
    lib.add_screenshot(new_shot(dir.path(), "kept", 2)).unwrap();
    fs::remove_file(&gone.path).unwrap();
    assert!(lib.rescan(dir.path(), |_| None).unwrap());
    assert_eq!(names(&lib), ["kept"]);
    assert!(!thumb.exists());
}

#[test]
fn a_rescan_keeps_screenshots_outside_the_clips_folder_and_of_an_unreadable_one() {
    let dir = tempfile::tempdir().unwrap();
    let lib = Library::open_in_memory().unwrap();
    let elsewhere = lib.add_screenshot(new_shot(&dir.path().join("old clips"), "a", 1)).unwrap();
    fs::remove_file(&elsewhere.path).unwrap();
    let clips = dir.path().join("clips");
    fs::create_dir_all(&clips).unwrap();
    assert!(!lib.rescan(&clips, |_| None).unwrap());
    assert!(lib.rescan(&dir.path().join("unplugged"), |_| None).is_err());
    assert_eq!(names(&lib), ["a"]);
}

#[test]
fn a_first_start_imports_hundreds_in_one_rescan() {
    let dir = tempfile::tempdir().unwrap();
    let lib = Library::open_in_memory().unwrap();
    let folder = dir.path().join(GAME).join("Screenshots");
    fs::create_dir_all(&folder).unwrap();
    let one = png(8, 8);
    for n in 0..300 {
        fs::write(folder.join(format!("shot {n}.png")), &one).unwrap();
    }
    let started = std::time::Instant::now();
    assert!(lib.rescan(dir.path(), |_| None).unwrap());
    assert_eq!(lib.list_screenshots().unwrap().len(), 300);
    assert!(lib.list_screenshots().unwrap().iter().all(|s| (s.width, s.height) == (8, 8)));
    // Listing again (every window focus) is cheap: nothing is read but the folders.
    let again = std::time::Instant::now();
    assert!(!lib.rescan(dir.path(), |_| None).unwrap());
    assert!(again.elapsed() < started.elapsed() + std::time::Duration::from_secs(1));
}

// ---- moves ----

#[test]
fn a_moved_screenshot_is_repointed_by_file_and_by_folder() {
    let dir = tempfile::tempdir().unwrap();
    let lib = Library::open_in_memory().unwrap();
    let old = dir.path().join("old");
    let new = dir.path().join("new");
    let a = lib.add_screenshot(new_shot(&old, "a", 1)).unwrap();
    lib.set_screenshot_favourite(a.id, true).unwrap();
    let b = lib.add_screenshot(new_shot(&old, "b", 2)).unwrap();

    // One file (a clips-folder move moves file by file), its path in another case.
    let to = new.join(GAME).join("Screenshots").join("a.png");
    lib.repoint_file(&PathBuf::from(a.path.to_string_lossy().to_uppercase()), &to).unwrap();
    let moved = lib.get_screenshot(a.id).unwrap();
    assert_eq!(moved.path, to);
    assert!(moved.favourite);
    assert_eq!(lib.get_screenshot(b.id).unwrap().path, b.path);

    // A whole folder.
    lib.repoint(&old, &new).unwrap();
    assert_eq!(lib.get_screenshot(b.id).unwrap().path, new.join(GAME).join("Screenshots").join("b.png"));
}

// ---- names and headers ----

#[test]
fn the_time_in_a_screenshots_name_is_its_creation_time() {
    assert_eq!(created_at_from_name("Ember Run 2026-12-14 09-05-03"), Some(local_unix(2026, 12, 14, 9, 5, 3)));
    assert_eq!(created_at_from_name("Ember Run 2026-12-14 09-05-03 (12)"), Some(local_unix(2026, 12, 14, 9, 5, 3)));
    assert_eq!(created_at_from_name("2026-12-14 23-59-59"), Some(local_unix(2026, 12, 14, 23, 59, 59)));
    assert_eq!(created_at_from_name("holiday"), None);
    assert_eq!(created_at_from_name("Ember Run 2026-13-14 09-05-03"), None);
    assert_eq!(created_at_from_name("Ember Run 2026-12-14 09-05-03 extra"), None);
}

#[test]
fn the_size_is_read_from_the_png_header_only() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("a.png");
    fs::write(&path, png(640, 360)).unwrap();
    assert_eq!(png_size(&path), Some((640, 360)));
    // The header is enough: the rest of the file is not read.
    let mut header = png(7, 5);
    header.truncate(24);
    fs::write(&path, &header).unwrap();
    assert_eq!(png_size(&path), Some((7, 5)));
    fs::write(&path, b"GIF89a....").unwrap();
    assert_eq!(png_size(&path), None);
    assert_eq!(png_size(&dir.path().join("missing.png")), None);
}

// ---- thumbnails ----

#[test]
fn missing_thumbnails_are_made_in_batches_and_a_failing_one_is_retried_a_few_times() {
    let dir = tempfile::tempdir().unwrap();
    let lib = Library::open_in_memory().unwrap();
    let total = SHOT_BATCH * 2 + 3;
    for n in 0..total {
        lib.add_screenshot(new_shot(dir.path(), &format!("s{n}"), n as i64)).unwrap();
    }
    let bad = lib.add_screenshot(new_shot(dir.path(), "bad", 999)).unwrap();
    let mut tries = Tries::new();
    let mut batches = Vec::new();
    let thumbs = dir.path().join("thumbs");
    fs::create_dir_all(&thumbs).unwrap();
    let mut make = |s: &Screenshot| {
        (s.name != "bad").then(|| {
            let jpg = thumbs.join(format!("{}.jpg", s.id));
            fs::write(&jpg, b"jpg").unwrap();
            jpg
        })
    };
    let filled = fill_screenshot_thumbnails(&lib, &mut tries, &mut make, |n| batches.push(n)).unwrap();
    assert_eq!(filled.changed, total);
    assert_eq!(filled.retry, 1);
    assert_eq!(batches, [SHOT_BATCH, SHOT_BATCH, 3], "one library-changed per batch, not per picture");
    let missing: Vec<i64> = lib.screenshots_missing_thumbnail().unwrap().iter().map(|s| s.id).collect();
    assert_eq!(missing, [bad.id]);
    for round in 2..=MAX_TRIES {
        let filled = fill_screenshot_thumbnails(&lib, &mut tries, &mut make, |_| {}).unwrap();
        assert_eq!((filled.changed, filled.retry), (0, usize::from(round < MAX_TRIES)), "round {round}");
    }
    assert_eq!(tries.get(&bad.id), Some(&MAX_TRIES));
    let mut called = false;
    fill_screenshot_thumbnails(&lib, &mut tries, |_| {
        called = true;
        None
    }, |_| {})
    .unwrap();
    assert!(!called, "no more tries in this run");
}

#[test]
fn slow_thumbnails_are_told_one_by_one_and_quick_ones_in_batches() {
    use std::cell::Cell;
    use std::time::{Duration, Instant};
    let dir = tempfile::tempdir().unwrap();
    let lib = Library::open_in_memory().unwrap();
    for n in 0..4 {
        lib.add_screenshot(new_shot(dir.path(), &format!("big{n}"), n)).unwrap();
    }
    let thumbs = dir.path().join("thumbs");
    fs::create_dir_all(&thumbs).unwrap();
    let start = Instant::now();
    let clock = Cell::new(start);
    let make = |s: &Screenshot| {
        // A large PNG: longer than the interval each.
        clock.set(clock.get() + SHOT_BATCH_INTERVAL + Duration::from_millis(200));
        let jpg = thumbs.join(format!("{}.jpg", s.id));
        fs::write(&jpg, b"jpg").unwrap();
        Some(jpg)
    };
    let mut batches = Vec::new();
    let filled = fill_screenshot_thumbnails_timed(&lib, &mut Tries::new(), make, |n| batches.push(n), || clock.get()).unwrap();
    assert_eq!(filled.changed, 4);
    assert_eq!(batches, [1, 1, 1, 1], "each slow picture is told as soon as it is made");

    // Quick ones (10 ms each): one telling per interval, the rest at the end.
    for n in 0..150 {
        lib.add_screenshot(new_shot(dir.path(), &format!("small{n}"), 100 + n)).unwrap();
    }
    let quick = |s: &Screenshot| {
        clock.set(clock.get() + Duration::from_millis(10));
        let jpg = thumbs.join(format!("{}.jpg", s.id));
        fs::write(&jpg, b"jpg").unwrap();
        Some(jpg)
    };
    let mut batches = Vec::new();
    fill_screenshot_thumbnails_timed(&lib, &mut Tries::new(), quick, |n| batches.push(n), || clock.get()).unwrap();
    assert_eq!(batches.iter().sum::<usize>(), 150);
    assert!(batches.iter().all(|&n| n <= SHOT_BATCH), "{batches:?}");
    assert_eq!(batches.len(), 6, "per batch of 25, not per picture: {batches:?}");
}

#[test]
fn a_quick_thumbnail_is_told_before_a_large_picture_starts() {
    use std::cell::{Cell, RefCell};
    use std::time::{Duration, Instant};
    let dir = tempfile::tempdir().unwrap();
    let lib = Library::open_in_memory().unwrap();
    // Newest first: a small one, then a large one.
    let large = lib
        .add_screenshot(NewScreenshot { size_bytes: LARGE_SHOT_BYTES, ..new_shot(dir.path(), "large", 1) })
        .unwrap();
    lib.add_screenshot(new_shot(dir.path(), "small", 2)).unwrap();
    let thumbs = dir.path().join("thumbs");
    fs::create_dir_all(&thumbs).unwrap();
    let clock = Cell::new(Instant::now());
    let log = RefCell::new(Vec::new());
    let make = |s: &Screenshot| {
        log.borrow_mut().push(format!("make {}", s.name));
        // The small one is quick (300 ms: past the gap, short of the interval), the large one slow.
        clock.set(clock.get() + if s.id == large.id { Duration::from_secs(5) } else { SHOT_MIN_GAP + Duration::from_millis(50) });
        let jpg = thumbs.join(format!("{}.jpg", s.id));
        fs::write(&jpg, b"jpg").unwrap();
        Some(jpg)
    };
    fill_screenshot_thumbnails_timed(&lib, &mut Tries::new(), make, |n| log.borrow_mut().push(format!("told {n}")), || clock.get())
        .unwrap();
    assert_eq!(*log.borrow(), ["make small", "told 1", "make large", "told 1"]);
}

#[test]
fn a_thumbnail_for_a_screenshot_deleted_meanwhile_is_not_kept() {
    let dir = tempfile::tempdir().unwrap();
    let lib = Library::open_in_memory().unwrap();
    let a = lib.add_screenshot(new_shot(dir.path(), "a", 1)).unwrap();
    let jpg = dir.path().join("a.jpg");
    let mut tries = Tries::new();
    let filled = fill_screenshot_thumbnails(&lib, &mut tries, |s| {
        fs::write(&jpg, b"jpg").unwrap();
        // Deleted while its picture was made.
        lib.delete_screenshot_with(s.id, remove).unwrap();
        Some(jpg.clone())
    }, |_| {})
    .unwrap();
    assert_eq!(filled.changed, 0);
    assert!(!jpg.exists(), "no litter");
    assert!(lib.get_screenshot(a.id).is_err());
    // And one that has a thumbnail keeps it.
    let b = lib.add_screenshot(new_shot(dir.path(), "b", 2)).unwrap();
    let first = dir.path().join("first.jpg");
    assert!(lib.set_screenshot_thumbnail(b.id, &b.path, &first).unwrap());
    assert!(!lib.set_screenshot_thumbnail(b.id, &b.path, &dir.path().join("second.jpg")).unwrap());
    assert_eq!(lib.get_screenshot(b.id).unwrap().thumbnail_path, Some(first));
}

#[test]
fn a_thumbnail_made_from_a_file_renamed_meanwhile_is_not_stored() {
    let dir = tempfile::tempdir().unwrap();
    let lib = Library::open_in_memory().unwrap();
    let a = lib.add_screenshot(new_shot(dir.path(), "a", 1)).unwrap();
    let renamed = lib.rename_screenshot(a.id, "b").unwrap();
    assert!(!lib.set_screenshot_thumbnail(a.id, &a.path, &dir.path().join("t.jpg")).unwrap(), "made from the old path");
    assert!(lib.set_screenshot_thumbnail(a.id, &renamed.path, &dir.path().join("t.jpg")).unwrap());
}

#[test]
fn a_new_screenshot_never_takes_the_id_or_picture_of_one_deleted_while_its_thumbnail_was_made() {
    let dir = tempfile::tempdir().unwrap();
    let lib = Library::open_in_memory().unwrap();
    lib.add_screenshot(new_shot(dir.path(), "older", 1)).unwrap();
    let newest = lib.add_screenshot(new_shot(dir.path(), "newest", 2)).unwrap();
    let jpg = dir.path().join("newest.jpg");
    let mut tries = Tries::new();
    let mut replacement = None;
    fill_screenshot_thumbnails(&lib, &mut tries, |s| {
        if s.id == newest.id {
            fs::write(&jpg, b"jpg").unwrap();
            // The highest id is deleted, and another screenshot saved, while the picture is made.
            lib.delete_screenshot_with(s.id, remove).unwrap();
            replacement = Some(lib.add_screenshot(new_shot(dir.path(), "replacement", 3)).unwrap());
            Some(jpg.clone())
        } else {
            None
        }
    }, |_| {})
    .unwrap();
    let replacement = replacement.unwrap();
    assert!(replacement.id > newest.id, "ids are never reused");
    assert_eq!(lib.get_screenshot(replacement.id).unwrap().thumbnail_path, None, "not the deleted one's picture");
    assert!(!jpg.exists());
}

#[test]
fn a_rescan_that_drops_the_newest_and_adds_another_gives_it_a_new_id() {
    let dir = tempfile::tempdir().unwrap();
    let lib = Library::open_in_memory().unwrap();
    lib.add_screenshot(new_shot(dir.path(), "older", 1)).unwrap();
    let newest = lib.add_screenshot(new_shot(dir.path(), "newest", 2)).unwrap();
    fs::remove_file(&newest.path).unwrap();
    shot_file(dir.path(), GAME, "dropped in", 2, 2);
    assert!(lib.rescan(dir.path(), |_| None).unwrap());
    let list = lib.list_screenshots().unwrap();
    let added = list.iter().find(|s| s.name == "dropped in").unwrap();
    assert!(added.id > newest.id, "{} must not reuse {}", added.id, newest.id);
    assert!(list.iter().all(|s| s.name != "newest"));
}

#[test]
fn a_screenshot_a_rescan_caught_half_written_gets_its_real_size() {
    let dir = tempfile::tempdir().unwrap();
    let lib = Library::open_in_memory().unwrap();
    let folder = dir.path().join(GAME).join("Screenshots");
    fs::create_dir_all(&folder).unwrap();
    let path = folder.join("Ember Run 2026-12-14 09-05-03.png");
    let full = png(32, 18);
    // The hotkey's write is under way when the focus rescan lists the folder.
    fs::write(&path, &full[..10]).unwrap();
    assert!(lib.rescan(dir.path(), |_| None).unwrap());
    let caught = lib.list_screenshots().unwrap().remove(0);
    assert_eq!((caught.width, caught.height, caught.size_bytes), (0, 0, 10));
    lib.set_screenshot_favourite(caught.id, true).unwrap();
    // The write ends: the save's values win.
    fs::write(&path, &full).unwrap();
    let saved = lib
        .add_screenshot(NewScreenshot {
            path: path.clone(),
            game_id: GAME_ID.into(),
            game_name: GAME.into(),
            created_at: 777,
            size_bytes: full.len() as i64,
            width: 32,
            height: 18,
        })
        .unwrap();
    assert_eq!(saved.id, caught.id);
    assert_eq!((saved.width, saved.height, saved.size_bytes, saved.created_at), (32, 18, full.len() as i64, 777));
    assert!(saved.favourite);
}

#[test]
fn a_rescan_corrects_a_row_whose_file_changed_size() {
    let dir = tempfile::tempdir().unwrap();
    let lib = Library::open_in_memory().unwrap();
    let folder = dir.path().join(GAME).join("Screenshots");
    fs::create_dir_all(&folder).unwrap();
    let path = folder.join("a.png");
    let full = png(32, 18);
    fs::write(&path, &full[..10]).unwrap();
    assert!(lib.rescan(dir.path(), |_| None).unwrap());
    let id = lib.list_screenshots().unwrap()[0].id;
    let stale = dir.path().join("stale.jpg");
    fs::write(&stale, b"jpg").unwrap();
    let partial = lib.get_screenshot(id).unwrap();
    lib.set_screenshot_thumbnail(id, &partial.path, &stale).unwrap();
    // The save never added its row (it failed), but the file is complete now.
    fs::write(&path, &full).unwrap();
    assert!(lib.rescan(dir.path(), |_| None).unwrap());
    let fixed = lib.get_screenshot(id).unwrap();
    assert_eq!((fixed.width, fixed.height, fixed.size_bytes), (32, 18, full.len() as i64));
    assert_eq!(fixed.thumbnail_path, None, "made again from the whole picture");
    assert!(!stale.exists());
    assert!(!lib.rescan(dir.path(), |_| None).unwrap(), "nothing more to correct");
}

#[test]
fn a_failed_screenshot_part_does_not_hide_what_the_clip_part_changed() {
    let dir = tempfile::tempdir().unwrap();
    let lib = Library::open_in_memory().unwrap();
    let clip = lib.add_clip(new_clip(dir.path(), GAME, GAME_ID, "gone")).unwrap();
    fs::remove_file(&clip.path).unwrap();
    // The screenshot part fails (its table cannot be written, standing in for the folder
    // vanishing between the two listings).
    shot_file(dir.path(), GAME, "new", 2, 2);
    lib.conn()
        .execute_batch("CREATE TRIGGER no_shots BEFORE INSERT ON screenshots BEGIN SELECT RAISE(ABORT, 'refused'); END;")
        .unwrap();
    assert!(lib.rescan(dir.path(), |_| None).unwrap(), "the clip part's change is reported");
    assert!(lib.list_clips().unwrap().is_empty());
}

#[test]
fn a_screenshot_row_is_found_by_its_path_in_any_case() {
    let dir = tempfile::tempdir().unwrap();
    let lib = Library::open_in_memory().unwrap();
    let a = lib.add_screenshot(new_shot(&dir.path().join("old clips"), "a", 1)).unwrap();
    assert_eq!(lib.screenshot_at(&PathBuf::from(a.path.to_string_lossy().to_uppercase())).unwrap(), Some(a.id));
    assert_eq!(lib.screenshot_at(&dir.path().join("none.png")).unwrap(), None);
}
