//! Schema version 4: favourite clips (`clips.favourite`) and the stored game order
//! (`games.position`, NULL until the user orders the games).

use std::fs;
use std::path::Path;

use rusqlite::Connection;

use super::db::tests::track;
use super::db::{SCHEMA_V1_FOR_TESTS, SCHEMA_V2_FOR_TESTS, SCHEMA_V3_FOR_TESTS};
use super::{Library, NewClip, ReplacedFile};
use crate::types::ClipLoudness;

/// The folder (and game) of the clips these tests make: an invented game.
const GAME: &str = "Ember Run";
const GAME_ID: &str = "test:ember-run";

/// Creates `<dir>\<GAME>\<stem>.mp4` and a `NewClip` of [`GAME`] pointing at it.
fn new_clip(dir: &Path, stem: &str, created_at: i64) -> NewClip {
    let game_dir = dir.join(GAME);
    fs::create_dir_all(&game_dir).unwrap();
    let path = game_dir.join(format!("{stem}.mp4"));
    fs::write(&path, b"video").unwrap();
    NewClip {
        path,
        game_id: GAME_ID.into(),
        game_name: GAME.into(),
        name: stem.into(),
        created_at,
        duration_ms: 30_000,
        size_bytes: 5,
        thumbnail_path: None,
        tracks: vec![],
    }
}

/// A database file at schema `version` (0: empty) holding one clip, as an older Overworld left it.
fn old_library(db: &Path, version: i64) {
    let conn = Connection::open(db).unwrap();
    for (step, schema) in [(1, SCHEMA_V1_FOR_TESTS), (2, SCHEMA_V2_FOR_TESTS), (3, SCHEMA_V3_FOR_TESTS)] {
        if step <= version {
            conn.execute_batch(schema).unwrap();
        }
    }
    conn.pragma_update(None, "user_version", version).unwrap();
    if version >= 1 {
        conn.execute("INSERT INTO games (id, name) VALUES ('steam:1', 'Ember Run')", []).unwrap();
        conn.execute(
            "INSERT INTO clips (path, game_id, name, created_at, duration_ms, size_bytes, thumbnail_path) \
             VALUES ('C:\\Clips\\Ember Run\\a.mp4', 'steam:1', 'a', 5, 1000, 10, NULL)",
            [],
        )
        .unwrap();
    }
}

fn game_positions(lib: &Library) -> Vec<(String, Option<i64>)> {
    let conn = lib.conn();
    let mut stmt = conn.prepare("SELECT id, position FROM games ORDER BY id").unwrap();
    let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
    rows.collect::<rusqlite::Result<_>>().unwrap()
}

#[test]
fn every_older_library_opens_with_no_favourites_and_no_game_order() {
    for version in 0..=3 {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("library.db");
        old_library(&db, version);
        let lib = Library::open(&db).unwrap();
        let schema: i64 = lib.conn().pragma_query_value(None, "user_version", |r| r.get(0)).unwrap();
        assert_eq!(schema, 5, "from version {version}");
        let clips = lib.list_clips().unwrap();
        assert_eq!(clips.len(), usize::from(version >= 1), "from version {version}");
        assert!(clips.iter().all(|c| !c.favourite), "from version {version}");
        if version >= 1 {
            assert_eq!(game_positions(&lib), vec![("steam:1".to_string(), None)]);
        }
        drop(lib);
        // Opening again changes nothing.
        let again = Library::open(&db).unwrap();
        assert_eq!(again.list_clips().unwrap(), clips, "from version {version}");
    }
}

#[test]
fn a_new_game_has_no_position() {
    let dir = tempfile::tempdir().unwrap();
    let lib = Library::open_in_memory().unwrap();
    lib.add_clip(new_clip(dir.path(), "a", 1)).unwrap();
    assert_eq!(game_positions(&lib), vec![(GAME_ID.to_string(), None)]);
}

#[test]
fn a_clip_is_made_a_favourite_and_back() {
    let dir = tempfile::tempdir().unwrap();
    let lib = Library::open_in_memory().unwrap();
    let a = lib.add_clip(new_clip(dir.path(), "a", 1)).unwrap();
    let b = lib.add_clip(new_clip(dir.path(), "b", 2)).unwrap();
    assert!(!a.favourite);
    let starred = lib.set_favourite(a.id, true).unwrap();
    assert!(starred.favourite);
    assert_eq!(starred, crate::types::Clip { favourite: true, ..a.clone() });
    assert!(lib.get(a.id).unwrap().favourite);
    assert!(!lib.get(b.id).unwrap().favourite, "only that clip");
    // Setting it again is no change, and it can be taken away.
    assert!(lib.set_favourite(a.id, true).unwrap().favourite);
    assert!(!lib.set_favourite(a.id, false).unwrap().favourite);
    assert!(matches!(lib.set_favourite(999, true), Err(crate::error::AppError::InvalidInput(_))));
}

fn normalised() -> Option<ClipLoudness> {
    Some(ClipLoudness { before_lufs: Some(-30.0), after_lufs: Some(-23.0) })
}

#[test]
fn a_favourite_stays_one_through_every_change_to_its_clip() {
    let dir = tempfile::tempdir().unwrap();
    let lib = Library::open_in_memory().unwrap();
    let mut c = new_clip(dir.path(), "a", 1);
    c.tracks = vec![track(1, "Game"), track(2, "Microphone")];
    let a = lib.add_clip(c).unwrap();
    lib.set_favourite(a.id, true).unwrap();
    let favourite = |lib: &Library| lib.get(a.id).unwrap().favourite;

    // Tags, rename, normalisation, remix.
    lib.set_tags(a.id, &["boss".to_string()]).unwrap();
    let renamed = lib.rename_clip(a.id, "b").unwrap();
    assert!(renamed.favourite);
    lib.set_loudness(a.id, normalised(), Some(9)).unwrap();
    assert!(favourite(&lib));
    lib.set_mix(a.id, &[1], |_, _, _| Ok(normalised())).unwrap();
    assert!(favourite(&lib));
    // A quick trim (its file replaced in place).
    let trimmed = lib
        .replace_clip_file(
            a.id,
            ReplacedFile {
                path: renamed.path.clone(),
                name: renamed.name.clone(),
                duration_ms: 1_000,
                size_bytes: 3,
                thumbnail_path: None,
                tracks: vec![track(1, "Game")],
                loudness: normalised(),
            },
        )
        .unwrap();
    assert!(trimmed.favourite);
    // An exported edit replacing it: the kept clip stays a favourite (the edit's own row,
    // never a favourite, goes).
    let edit = lib.add_clip(new_clip(dir.path(), "b (2)", 9)).unwrap();
    assert!(lib.take_over(a.id, edit.id).unwrap().favourite);
    // A file moved by the app (one file, then the whole clips folder).
    let clip = lib.get(a.id).unwrap();
    let moved = clip.path.with_file_name("c.mp4");
    fs::rename(&clip.path, &moved).unwrap();
    lib.repoint_file(&clip.path, &moved).unwrap();
    assert!(favourite(&lib));
    let new_dir = dir.path().join("moved");
    fs::create_dir_all(new_dir.join(GAME)).unwrap();
    fs::rename(&moved, new_dir.join(GAME).join("c.mp4")).unwrap();
    lib.repoint(dir.path(), &new_dir).unwrap();
    assert!(favourite(&lib));
    // A rescan of the new folder finds it again (and adds another file beside it).
    fs::write(new_dir.join(GAME).join("found.mp4"), b"video").unwrap();
    assert!(lib.rescan(&new_dir, |_| Some(1000)).unwrap());
    assert!(favourite(&lib));
    let found = lib.list_clips().unwrap().into_iter().find(|c| c.name == "found").unwrap();
    assert!(!found.favourite, "a file the rescan adds is not a favourite");
    // Missing media filled in later.
    lib.fill_missing_media(a.id, Some(5), &[], Some(&dir.path().join("t.jpg"))).unwrap();
    assert!(favourite(&lib));
}

#[test]
fn an_imported_clip_can_be_a_favourite_and_stays_one_when_the_import_runs_again() {
    let dir = tempfile::tempdir().unwrap();
    let lib = Library::open_in_memory().unwrap();
    let source = super::ImportSource {
        origin: crate::types::ClipOrigin::Medal,
        key: "medal:a".into(),
        path: dir.path().join("Medal").join("a.mp4"),
        size: 5,
        mtime: 1_700_000_000,
    };
    let clip = lib.add_imported_clip(new_clip(dir.path(), "imported", 10), &source, 99).unwrap();
    assert!(!clip.favourite);
    assert!(lib.set_favourite(clip.id, true).unwrap().favourite);
    // A new import skips the source it already copied: the clip is left as it is.
    assert!(lib.was_imported(&source).unwrap());
    assert!(lib.get(clip.id).unwrap().favourite);
    // Found again by a rescan after its row was dropped: it is the same import (its origin
    // comes back) but a new row, which starts as no favourite, like its tags.
    let aside = dir.path().join("aside.mp4");
    fs::rename(&clip.path, &aside).unwrap();
    assert!(lib.rescan(dir.path(), |_| None).unwrap());
    fs::rename(&aside, &clip.path).unwrap();
    assert!(lib.rescan(dir.path(), |_| Some(1000)).unwrap());
    let back = lib.list_clips().unwrap();
    assert_eq!(back[0].origin, Some(crate::types::ClipOrigin::Medal));
    assert!(!back[0].favourite);
}
