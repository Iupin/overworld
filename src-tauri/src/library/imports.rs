//! Clips imported from another program (Medal): their origin, and the record of imported
//! source files that makes a new import skip them (see `medal_import`).

use std::path::{Path, PathBuf};

use rusqlite::{params, Connection, OptionalExtension};

use super::db::{get_clip, insert_clip, path_text, Library, NewClip};
use crate::error::Result;
use crate::types::{Clip, ClipOrigin};

/// One source file as an import sees it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportSource {
    pub origin: ClipOrigin,
    /// Stable identity in the other program (Medal's clip id), else one built from the file
    /// (see [`ImportSource::file_key`]).
    pub key: String,
    /// The file's path in the other program's folder.
    pub path: PathBuf,
    pub size: u64,
    /// Modified time, Unix seconds.
    pub mtime: i64,
}

impl ImportSource {
    /// The key of a file the other program's list does not know: its name, size and time.
    pub fn file_key(path: &Path, size: u64, mtime: i64) -> String {
        format!("file:{}:{size}:{mtime}", source_name(path))
    }
}

/// The lowercased file name, how sources are compared across folders.
fn source_name(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().to_lowercase())
        .unwrap_or_default()
}

impl Library {
    /// Whether `source` was imported before (also if its clip has since been deleted): its key
    /// is recorded, or a file of the same name, size and time is (the same file reached
    /// through another folder, or without Medal's list).
    pub fn was_imported(&self, source: &ImportSource) -> Result<bool> {
        let conn = self.conn();
        let by_key = conn
            .query_row(
                "SELECT 1 FROM imports WHERE source_kind = ?1 AND source_key = ?2",
                params![source.origin.as_str(), source.key],
                |_| Ok(()),
            )
            .optional()?
            .is_some();
        if by_key {
            return Ok(true);
        }
        let by_file = conn
            .query_row(
                "SELECT 1 FROM imports WHERE source_kind = ?1 AND source_name = ?2 AND size = ?3 AND mtime = ?4",
                params![
                    source.origin.as_str(),
                    source_name(&source.path),
                    i64::try_from(source.size).unwrap_or(i64::MAX),
                    source.mtime
                ],
                |_| Ok(()),
            )
            .optional()?
            .is_some();
        Ok(by_file)
    }

    /// Adds an imported clip with its origin and the record of its source, in one
    /// transaction: neither is stored if either fails.
    pub fn add_imported_clip(&self, clip: NewClip, source: &ImportSource, imported_at: i64) -> Result<Clip> {
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        let id = insert_clip(&tx, &clip)?;
        tx.execute(
            "UPDATE clips SET origin = ?1 WHERE id = ?2",
            params![source.origin.as_str(), id],
        )?;
        tx.execute(
            "INSERT INTO imports (source_kind, source_key, source_name, source_path, size, mtime, \
             clip_id, dest_path, imported_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            params![
                source.origin.as_str(),
                source.key,
                source_name(&source.path),
                path_text(&source.path),
                i64::try_from(source.size).unwrap_or(i64::MAX),
                source.mtime,
                id,
                path_text(&clip.path),
                imported_at
            ],
        )?;
        tx.commit()?;
        get_clip(&conn, id)
    }

    /// Whether a clip row has this path (compared ignoring case), whether or not its file is
    /// there (a name the import must not take).
    pub fn has_clip_at(&self, path: &Path) -> Result<bool> {
        let found = self
            .conn()
            .query_row("SELECT 1 FROM clips WHERE lower(path) = lower(?1)", [path_text(path)], |_| Ok(()))
            .optional()?;
        Ok(found.is_some())
    }

    /// Takes over a file an import already put at `clip.path` but never recorded (the app
    /// stopped between the rename and the database): the clip row there (added by a rescan,
    /// with no origin) gets the origin and the record, or a row is added. Refused when the
    /// row there is already another imported clip.
    pub fn adopt_imported_file(&self, clip: NewClip, source: &ImportSource, imported_at: i64) -> Result<Clip> {
        let existing: Option<(i64, Option<String>)> = self
            .conn()
            .query_row(
                "SELECT id, origin FROM clips WHERE lower(path) = lower(?1)",
                [path_text(&clip.path)],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let Some((id, origin)) = existing else {
            return self.add_imported_clip(clip, source, imported_at);
        };
        if origin.is_some() {
            return Err(crate::error::AppError::InvalidInput("that file is another imported clip".into()));
        }
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        tx.execute("UPDATE clips SET origin = ?1 WHERE id = ?2", params![source.origin.as_str(), id])?;
        tx.execute(
            "INSERT INTO imports (source_kind, source_key, source_name, source_path, size, mtime, \
             clip_id, dest_path, imported_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            params![
                source.origin.as_str(),
                source.key,
                source_name(&source.path),
                path_text(&source.path),
                i64::try_from(source.size).unwrap_or(i64::MAX),
                source.mtime,
                id,
                path_text(&clip.path),
                imported_at
            ],
        )?;
        tx.commit()?;
        get_clip(&conn, id)
    }

    /// Every game the library knows (also those without clips now): `(id, name)`, by id.
    pub fn game_names(&self) -> Result<Vec<(String, String)>> {
        let conn = self.conn();
        let mut stmt = conn.prepare("SELECT id, name FROM games ORDER BY id")?;
        let games = stmt
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(games)
    }
}

/// For a rescan that has just added clip `id` at `path` (`size` bytes): if that file is an
/// imported clip whose row was dropped earlier (its import record has no clip, names this path
/// and has this size), the record points at the new row and the row gets the record's origin.
/// Paths are compared ignoring case. Records of clips the user deleted name no path.
pub(super) fn adopt_import(conn: &Connection, id: i64, path: &Path, size: i64) -> Result<()> {
    let wanted = path_text(path).to_lowercase();
    let orphans: Vec<(i64, String, String, i64)> = {
        let mut stmt = conn.prepare(
            "SELECT id, source_kind, dest_path, size FROM imports WHERE clip_id IS NULL AND dest_path <> '' ORDER BY id DESC",
        )?;
        let rows = stmt
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        rows
    };
    let Some((record, kind, _, _)) =
        orphans.into_iter().find(|(_, _, dest, bytes)| dest.to_lowercase() == wanted && *bytes == size)
    else {
        return Ok(());
    };
    conn.execute("UPDATE imports SET clip_id = ?1 WHERE id = ?2", params![id, record])?;
    if let Some(origin) = ClipOrigin::parse(&kind) {
        conn.execute("UPDATE clips SET origin = ?1 WHERE id = ?2", params![origin.as_str(), id])?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library::db::tests::new_clip;
    use std::fs;

    fn source(dir: &Path, key: &str) -> ImportSource {
        ImportSource {
            origin: ClipOrigin::Medal,
            key: key.into(),
            path: dir.join("Medal").join("Clips").join("Ember Run").join("MedalTVEmberRun20261201120000000.mp4"),
            size: 5,
            mtime: 1_700_000_000,
        }
    }

    fn import_one(lib: &Library, dir: &Path, stem: &str, key: &str) -> Clip {
        lib.add_imported_clip(new_clip(dir, stem, 10), &source(dir, key), 99).unwrap()
    }

    #[test]
    fn an_imported_clip_carries_its_origin_and_others_none() {
        let dir = tempfile::tempdir().unwrap();
        let lib = Library::open_in_memory().unwrap();
        let recorded = lib.add_clip(new_clip(dir.path(), "recorded", 1)).unwrap();
        let imported = import_one(&lib, dir.path(), "imported", "medal:a");
        assert_eq!(recorded.origin, None);
        assert_eq!(imported.origin, Some(ClipOrigin::Medal));
        assert_eq!(lib.get(imported.id).unwrap().origin, Some(ClipOrigin::Medal));
        let listed = lib.list_clips().unwrap();
        assert_eq!(listed.iter().filter(|c| c.origin == Some(ClipOrigin::Medal)).count(), 1);
    }

    #[test]
    fn a_source_is_known_by_key_or_by_name_size_and_time() {
        let dir = tempfile::tempdir().unwrap();
        let lib = Library::open_in_memory().unwrap();
        let known = source(dir.path(), "medal:a");
        assert!(!lib.was_imported(&known).unwrap());
        import_one(&lib, dir.path(), "imported", "medal:a");
        assert!(lib.was_imported(&known).unwrap());
        // The same file reached without Medal's list (another key, same name, size, time).
        let mut moved = known.clone();
        moved.key = ImportSource::file_key(&moved.path, moved.size, moved.mtime);
        moved.path = dir.path().join("elsewhere").join("MEDALTVEMBERRUN20261201120000000.MP4");
        assert!(lib.was_imported(&moved).unwrap());
        // Another file.
        let mut other = moved.clone();
        other.size = 6;
        assert!(!lib.was_imported(&other).unwrap());
    }

    #[test]
    fn the_record_outlives_a_deleted_clip() {
        let dir = tempfile::tempdir().unwrap();
        let lib = Library::open_in_memory().unwrap();
        let clip = import_one(&lib, dir.path(), "imported", "medal:a");
        lib.delete_clip_with(clip.id, |p| Ok(fs::remove_file(p)?)).unwrap();
        assert!(lib.list_clips().unwrap().is_empty());
        assert!(lib.was_imported(&source(dir.path(), "medal:a")).unwrap());
    }

    #[test]
    fn nothing_is_stored_when_the_clip_cannot_be_added() {
        let dir = tempfile::tempdir().unwrap();
        let lib = Library::open_in_memory().unwrap();
        lib.add_clip(new_clip(dir.path(), "taken", 1)).unwrap();
        // Same path as the clip above: the insert fails.
        assert!(lib.add_imported_clip(new_clip(dir.path(), "taken", 2), &source(dir.path(), "medal:b"), 1).is_err());
        assert!(!lib.was_imported(&source(dir.path(), "medal:b")).unwrap());
        assert_eq!(lib.list_clips().unwrap().len(), 1);
    }

    #[test]
    fn a_rescan_that_finds_an_imported_file_again_keeps_its_origin() {
        let dir = tempfile::tempdir().unwrap();
        let lib = Library::open_in_memory().unwrap();
        let clip = import_one(&lib, dir.path(), "imported", "medal:a");
        // Renamed in Overworld: the record follows the path.
        let clip = lib.rename_clip(clip.id, "Best moment").unwrap();
        // The file goes away (the rescan drops its row), then comes back.
        let aside = dir.path().join("aside.mp4");
        fs::rename(&clip.path, &aside).unwrap();
        assert!(lib.rescan(dir.path(), |_| None).unwrap());
        assert!(lib.list_clips().unwrap().is_empty());
        fs::rename(&aside, &clip.path).unwrap();
        assert!(lib.rescan(dir.path(), |_| Some(1000)).unwrap());
        let back = lib.list_clips().unwrap();
        assert_eq!(back.len(), 1);
        assert_eq!(back[0].path, clip.path);
        assert_eq!(back[0].origin, Some(ClipOrigin::Medal));
        // A file the rescan finds that was never imported has none.
        fs::write(dir.path().join("Hades").join("dropped.mp4"), b"x").unwrap();
        assert!(lib.rescan(dir.path(), |_| None).unwrap());
        let dropped = lib.list_clips().unwrap().into_iter().find(|c| c.name == "dropped").unwrap();
        assert_eq!(dropped.origin, None);
    }

    #[test]
    fn a_rescan_gives_the_origin_only_to_the_same_file() {
        let dir = tempfile::tempdir().unwrap();
        let lib = Library::open_in_memory().unwrap();
        let clip = import_one(&lib, dir.path(), "imported", "medal:a");
        // The file goes away (the rescan drops its row); another file appears at its path.
        fs::remove_file(&clip.path).unwrap();
        assert!(lib.rescan(dir.path(), |_| None).unwrap());
        fs::write(&clip.path, b"another recording, not the import").unwrap();
        assert!(lib.rescan(dir.path(), |_| Some(1000)).unwrap());
        assert_eq!(lib.list_clips().unwrap()[0].origin, None);
    }

    #[test]
    fn a_file_where_a_deleted_import_was_is_not_taken_for_it() {
        let dir = tempfile::tempdir().unwrap();
        let lib = Library::open_in_memory().unwrap();
        let clip = import_one(&lib, dir.path(), "imported", "medal:a");
        let bytes = fs::read(&clip.path).unwrap();
        lib.delete_clip_with(clip.id, |p| Ok(fs::remove_file(p)?)).unwrap();
        // A new file of the same size later at that path.
        fs::write(&clip.path, &bytes).unwrap();
        assert!(lib.rescan(dir.path(), |_| Some(1000)).unwrap());
        assert_eq!(lib.list_clips().unwrap()[0].origin, None);
        assert!(lib.was_imported(&source(dir.path(), "medal:a")).unwrap(), "the source is still known");
    }

    #[test]
    fn a_folder_move_keeps_the_record_on_the_clip() {
        let dir = tempfile::tempdir().unwrap();
        let lib = Library::open_in_memory().unwrap();
        let clip = import_one(&lib, dir.path(), "imported", "medal:a");
        let new_dir = dir.path().join("new");
        lib.repoint(dir.path(), &new_dir).unwrap();
        let conn = lib.conn();
        let dest: String = conn
            .query_row("SELECT dest_path FROM imports WHERE clip_id = ?1", [clip.id], |r| r.get(0))
            .unwrap();
        assert_eq!(PathBuf::from(dest), new_dir.join("Hades").join("imported.mp4"));
    }

    #[test]
    fn game_names_lists_every_known_game() {
        let dir = tempfile::tempdir().unwrap();
        let lib = Library::open_in_memory().unwrap();
        assert!(lib.game_names().unwrap().is_empty());
        lib.add_clip(new_clip(dir.path(), "a", 1)).unwrap();
        assert_eq!(lib.game_names().unwrap(), vec![("steam:1145360".to_string(), "Hades".to_string())]);
    }

    #[test]
    fn a_version_1_database_opens_keeps_its_clips_and_gains_origins() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("library.db");
        {
            let conn = Connection::open(&db).unwrap();
            conn.execute_batch(super::super::db::SCHEMA_V1_FOR_TESTS).unwrap();
            conn.pragma_update(None, "user_version", 1).unwrap();
            conn.execute("INSERT INTO games (id, name) VALUES ('steam:1', 'Ember Run')", []).unwrap();
            conn.execute(
                "INSERT INTO clips (path, game_id, name, created_at, duration_ms, size_bytes, thumbnail_path) \
                 VALUES ('C:\\Clips\\Ember Run\\a.mp4', 'steam:1', 'a', 5, 1000, 10, NULL)",
                [],
            )
            .unwrap();
        }
        let lib = Library::open(&db).unwrap();
        let clips = lib.list_clips().unwrap();
        assert_eq!(clips.len(), 1);
        assert_eq!((clips[0].name.as_str(), clips[0].origin), ("a", None));
        let version: i64 = lib.conn().pragma_query_value(None, "user_version", |r| r.get(0)).unwrap();
        assert_eq!(version, 2);
        drop(lib);
        // Opening again changes nothing.
        let again = Library::open(&db).unwrap();
        assert_eq!(again.list_clips().unwrap(), clips);
    }
}
