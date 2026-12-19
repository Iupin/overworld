//! The library's loudness state (schema version 3): whether a clip's mix is normalised and
//! its loudness before and after.

use std::fs;

use rusqlite::Connection;

use super::db::tests::{new_clip, track};
use super::db::SCHEMA_V2_FOR_TESTS;
use super::{Library, ReplacedFile};
use crate::types::ClipLoudness;

fn normalised(before: f64, after: f64) -> Option<ClipLoudness> {
    Some(ClipLoudness { before_lufs: Some(before), after_lufs: Some(after) })
}

#[test]
fn a_version_2_library_opens_with_every_clip_not_normalised() {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("library.db");
    {
        let conn = Connection::open(&db).unwrap();
        conn.execute_batch(super::db::SCHEMA_V1_FOR_TESTS).unwrap();
        conn.execute_batch(SCHEMA_V2_FOR_TESTS).unwrap();
        conn.pragma_update(None, "user_version", 2).unwrap();
        conn.execute("INSERT INTO games (id, name) VALUES ('steam:1', 'Ember Run')", []).unwrap();
        conn.execute(
            "INSERT INTO clips (path, game_id, name, created_at, duration_ms, size_bytes, thumbnail_path, origin) \
             VALUES ('C:\\Clips\\Ember Run\\a.mp4', 'steam:1', 'a', 5, 1000, 10, NULL, 'medal')",
            [],
        )
        .unwrap();
    }
    let lib = Library::open(&db).unwrap();
    let clips = lib.list_clips().unwrap();
    assert_eq!(clips.len(), 1);
    assert_eq!(clips[0].loudness, None);
    assert_eq!(clips[0].origin, Some(crate::types::ClipOrigin::Medal));
    let version: i64 = lib.conn().pragma_query_value(None, "user_version", |r| r.get(0)).unwrap();
    assert_eq!(version, 5);
    drop(lib);
    let again = Library::open(&db).unwrap();
    assert_eq!(again.list_clips().unwrap(), clips);
}

#[test]
fn new_clips_are_not_normalised_until_marked() {
    let dir = tempfile::tempdir().unwrap();
    let lib = Library::open_in_memory().unwrap();
    let added = lib.add_clip(new_clip(dir.path(), "a", 7)).unwrap();
    assert_eq!(added.loudness, None);
    let marked = lib.set_loudness(added.id, normalised(-31.2, -23.0), Some(77)).unwrap();
    assert_eq!(marked.loudness, normalised(-31.2, -23.0));
    assert_eq!(marked.size_bytes, 77);
    // Only the loudness and the size: the creation time and everything else stay.
    assert_eq!(marked.created_at, 7);
    assert_eq!((marked.name.as_str(), marked.duration_ms), (added.name.as_str(), added.duration_ms));
    assert_eq!(lib.get(added.id).unwrap(), marked);
    // Without a size, the size stays; no sound to normalise is stored as such.
    let silent = ClipLoudness { before_lufs: None, after_lufs: None };
    let marked = lib.set_loudness(added.id, Some(silent), None).unwrap();
    assert_eq!((marked.loudness, marked.size_bytes), (Some(silent), 77));
    // And it can be cleared again.
    assert_eq!(lib.set_loudness(added.id, None, None).unwrap().loudness, None);
    assert!(lib.set_loudness(999, None, None).is_err());
}

#[test]
fn a_mix_change_records_the_loudness_its_remix_reports() {
    let dir = tempfile::tempdir().unwrap();
    let lib = Library::open_in_memory().unwrap();
    let mut c = new_clip(dir.path(), "a", 1);
    c.tracks = vec![track(1, "Game"), track(2, "Microphone")];
    let added = lib.add_clip(c).unwrap();
    lib.set_loudness(added.id, normalised(-30.0, -23.0), None).unwrap();
    // Normalisation off: the new mix is not normalised.
    let clip = lib.set_mix(added.id, &[1], |_, _, _| Ok(None)).unwrap();
    assert_eq!(clip.loudness, None);
    // On: the remix normalised it.
    let clip = lib.set_mix(added.id, &[1, 2], |_, _, _| Ok(normalised(-28.0, -23.1))).unwrap();
    assert_eq!(clip.loudness, normalised(-28.0, -23.1));
    // A failed remix changes nothing.
    assert!(lib.set_mix(added.id, &[2], |_, _, _| Err(crate::error::AppError::Ffmpeg("x".into()))).is_err());
    assert_eq!(lib.get(added.id).unwrap().loudness, normalised(-28.0, -23.1));
}

#[test]
fn a_replaced_file_brings_its_own_loudness_and_a_take_over_the_new_files() {
    let dir = tempfile::tempdir().unwrap();
    let lib = Library::open_in_memory().unwrap();
    let keep = lib.add_clip(new_clip(dir.path(), "a", 7)).unwrap();
    lib.set_loudness(keep.id, normalised(-30.0, -23.0), None).unwrap();
    // A trim keeps the stream, so it passes the loudness on.
    let file = ReplacedFile {
        path: keep.path.clone(),
        name: keep.name.clone(),
        duration_ms: 10_000,
        size_bytes: 3,
        thumbnail_path: None,
        tracks: vec![],
        loudness: normalised(-30.0, -23.0),
    };
    assert_eq!(lib.replace_clip_file(keep.id, file).unwrap().loudness, normalised(-30.0, -23.0));
    // An exported edit replacing it: the edit's own state (here: not normalised).
    let edit = lib.add_clip(new_clip(dir.path(), "a (2)", 9)).unwrap();
    assert_eq!(lib.take_over(keep.id, edit.id).unwrap().loudness, None);
    let edit = lib.add_clip(new_clip(dir.path(), "a (3)", 9)).unwrap();
    lib.set_loudness(edit.id, normalised(-20.0, -23.0), None).unwrap();
    assert_eq!(lib.take_over(keep.id, edit.id).unwrap().loudness, normalised(-20.0, -23.0));
}

#[test]
fn a_rescan_keeps_the_state_of_the_clips_it_finds_again() {
    let dir = tempfile::tempdir().unwrap();
    let lib = Library::open_in_memory().unwrap();
    let a = lib.add_clip(new_clip(dir.path(), "a", 1)).unwrap();
    lib.set_loudness(a.id, normalised(-31.0, -23.0), None).unwrap();
    // A file the rescan adds (beside the first), and one it drops.
    fs::write(a.path.with_file_name("found.mp4"), b"video").unwrap();
    let gone = lib.add_clip(new_clip(dir.path(), "gone", 2)).unwrap();
    fs::remove_file(&gone.path).unwrap();
    assert!(lib.rescan(dir.path(), |_| Some(1000)).unwrap());
    let clips = lib.list_clips().unwrap();
    assert_eq!(clips.len(), 2);
    assert_eq!(lib.get(a.id).unwrap().loudness, normalised(-31.0, -23.0));
    let found = clips.iter().find(|c| c.name == "found").unwrap();
    assert_eq!(found.loudness, None);
}

#[test]
fn moving_and_renaming_keep_the_state() {
    let dir = tempfile::tempdir().unwrap();
    let lib = Library::open_in_memory().unwrap();
    let a = lib.add_clip(new_clip(dir.path(), "a", 1)).unwrap();
    lib.set_loudness(a.id, normalised(-31.0, -23.0), None).unwrap();
    let renamed = lib.rename_clip(a.id, "b").unwrap();
    assert_eq!(renamed.loudness, normalised(-31.0, -23.0));
    let moved = renamed.path.with_file_name("c.mp4");
    fs::rename(&renamed.path, &moved).unwrap();
    lib.repoint_file(&renamed.path, &moved).unwrap();
    assert_eq!(lib.get(a.id).unwrap().loudness, normalised(-31.0, -23.0));
}
