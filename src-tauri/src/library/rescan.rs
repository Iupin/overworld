//! Reconciling the database with files on disk.

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use rusqlite::{params, Connection, OptionalExtension};

use super::db::{delete_unused_tags, insert_clip, path_text, Library, NewClip};
use crate::error::Result;

impl Library {
    /// Reconciles the database with the clips folder: rows whose file is gone are
    /// removed, and `.mp4` files in a first-level subfolder of `clips_dir` that have no
    /// row are added (`probe` supplies their duration). Returns whether anything changed.
    ///
    /// Fails, changing nothing, if `clips_dir` cannot be read, so an unplugged drive does
    /// not empty the library.
    pub fn rescan(&self, clips_dir: &Path, probe: impl Fn(&Path) -> Option<i64>) -> Result<bool> {
        let on_disk = clip_files(clips_dir)?;

        let known: Vec<(i64, PathBuf)> = {
            let conn = self.conn();
            let mut stmt = conn.prepare("SELECT id, path FROM clips")?;
            let rows = stmt
                .query_map([], |r| {
                    Ok((r.get(0)?, PathBuf::from(r.get::<_, String>(1)?)))
                })?
                .collect::<rusqlite::Result<_>>()?;
            rows
        };
        // File checks and probing happen without the lock held.
        let (present, gone): (Vec<_>, Vec<_>) = known.into_iter().partition(|(_, p)| p.exists());
        let present: HashSet<String> = present.iter().map(|(_, p)| path_key(p)).collect();
        let new_files: Vec<FoundClip> = on_disk
            .into_iter()
            .filter(|f| !present.contains(&path_key(&f.path)))
            .filter_map(|f| f.describe(&probe))
            .collect();

        if gone.is_empty() && new_files.is_empty() {
            return Ok(false);
        }
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        for (id, _) in &gone {
            tx.execute("DELETE FROM clips WHERE id = ?1", [id])?;
        }
        for found in new_files {
            let path = path_text(&found.path);
            let exists = tx
                .query_row("SELECT 1 FROM clips WHERE path = ?1", [&path], |_| Ok(()))
                .optional()?
                .is_some();
            if exists {
                continue; // added by someone else since the scan
            }
            let game_id = game_id_for_folder(&tx, &found.folder)?;
            let game_name = tx
                .query_row("SELECT name FROM games WHERE id = ?1", [&game_id], |r| {
                    r.get(0)
                })
                .optional()?
                .unwrap_or_else(|| found.folder.clone());
            insert_clip(
                &tx,
                &NewClip {
                    path: found.path,
                    game_id,
                    game_name,
                    name: found.stem,
                    created_at: found.created_at,
                    duration_ms: found.duration_ms,
                    size_bytes: found.size_bytes,
                    thumbnail_path: None,
                    tracks: Vec::new(),
                },
            )?;
        }
        delete_unused_tags(&tx)?;
        tx.commit()?;
        Ok(true)
    }

    /// Rewrites clip and thumbnail paths under `old_dir` to the same place under `new_dir`,
    /// after the clips folder has moved.
    pub fn repoint(&self, old_dir: &Path, new_dir: &Path) -> Result<()> {
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        let rows: Vec<(i64, PathBuf, Option<PathBuf>)> = {
            let mut stmt = tx.prepare("SELECT id, path, thumbnail_path FROM clips")?;
            let rows = stmt
                .query_map([], |r| {
                    Ok((
                        r.get(0)?,
                        PathBuf::from(r.get::<_, String>(1)?),
                        r.get::<_, Option<String>>(2)?.map(PathBuf::from),
                    ))
                })?
                .collect::<rusqlite::Result<_>>()?;
            rows
        };
        let moved = |p: &Path| p.strip_prefix(old_dir).ok().map(|rest| new_dir.join(rest));
        for (id, path, thumbnail) in rows {
            let new_path = moved(&path);
            let new_thumbnail = thumbnail.as_deref().and_then(moved);
            if new_path.is_none() && new_thumbnail.is_none() {
                continue;
            }
            tx.execute(
                "UPDATE clips SET path = ?1, thumbnail_path = ?2 WHERE id = ?3",
                params![
                    path_text(&new_path.unwrap_or(path)),
                    new_thumbnail.or(thumbnail).as_deref().map(path_text),
                    id
                ],
            )?;
        }
        tx.commit()?;
        Ok(())
    }
}

/// A `.mp4` file found in a game folder.
struct ClipFile {
    path: PathBuf,
    folder: String,
}

/// A `ClipFile` with what is needed to add it.
struct FoundClip {
    path: PathBuf,
    folder: String,
    stem: String,
    created_at: i64,
    duration_ms: i64,
    size_bytes: i64,
}

impl ClipFile {
    /// `None` if the file vanished or cannot be read since it was listed.
    fn describe(self, probe: &impl Fn(&Path) -> Option<i64>) -> Option<FoundClip> {
        let meta = fs::metadata(&self.path).ok()?;
        let stem = self.path.file_stem()?.to_string_lossy().into_owned();
        let created_at = meta
            .modified()
            .map(|t| chrono::DateTime::<chrono::Utc>::from(t).timestamp())
            .unwrap_or(0);
        Some(FoundClip {
            duration_ms: probe(&self.path).unwrap_or(0),
            size_bytes: i64::try_from(meta.len()).unwrap_or(i64::MAX),
            created_at,
            stem,
            path: self.path,
            folder: self.folder,
        })
    }
}

/// `.mp4` files (any case) directly inside the first-level subfolders of `clips_dir`.
/// Unreadable subfolders are skipped; an unreadable `clips_dir` is an error.
fn clip_files(clips_dir: &Path) -> Result<Vec<ClipFile>> {
    let mut found = Vec::new();
    for entry in fs::read_dir(clips_dir)? {
        let folder_path = entry?.path();
        if !folder_path.is_dir() {
            continue;
        }
        let Some(folder) = folder_path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
        else {
            continue;
        };
        let Ok(files) = fs::read_dir(&folder_path) else {
            continue;
        };
        for path in files.filter_map(|e| e.ok()).map(|e| e.path()) {
            let is_mp4 = path
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("mp4"));
            if is_mp4 && path.is_file() {
                found.push(ClipFile {
                    path,
                    folder: folder.clone(),
                });
            }
        }
    }
    Ok(found)
}

/// The existing game named `folder`, else `folder:<lowercased folder>`.
fn game_id_for_folder(conn: &Connection, folder: &str) -> Result<String> {
    let existing = conn
        .query_row(
            "SELECT id FROM games WHERE name = ?1 ORDER BY id LIMIT 1",
            [folder],
            |r| r.get(0),
        )
        .optional()?;
    Ok(existing.unwrap_or_else(|| format!("folder:{}", folder.to_lowercase())))
}

/// Windows paths compare case-insensitively.
fn path_key(path: &Path) -> String {
    path_text(path).to_lowercase()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library::db::tests::new_clip;
    use std::fs;

    fn no_probe(_: &Path) -> Option<i64> {
        None
    }

    #[test]
    fn rescan_drops_rows_of_deleted_files() {
        let dir = tempfile::tempdir().unwrap();
        let lib = Library::open_in_memory().unwrap();
        let gone = lib.add_clip(new_clip(dir.path(), "gone", 1)).unwrap();
        let kept = lib.add_clip(new_clip(dir.path(), "kept", 2)).unwrap();
        fs::remove_file(&gone.path).unwrap();
        assert!(lib.rescan(dir.path(), no_probe).unwrap());
        assert_eq!(lib.list_clips().unwrap(), vec![kept]);
    }

    #[test]
    fn rescan_adds_dropped_in_files_and_ignores_others() {
        let dir = tempfile::tempdir().unwrap();
        let lib = Library::open_in_memory().unwrap();
        let hades = dir.path().join("Hades");
        fs::create_dir_all(&hades).unwrap();
        fs::write(hades.join("foo.mp4"), b"12345678").unwrap();
        fs::write(hades.join("notes.txt"), b"x").unwrap();
        fs::write(dir.path().join("top.mp4"), b"x").unwrap();
        let deep = hades.join("deeper");
        fs::create_dir_all(&deep).unwrap();
        fs::write(deep.join("deep.mp4"), b"x").unwrap();

        assert!(lib.rescan(dir.path(), |_| Some(12_000)).unwrap());

        let clips = lib.list_clips().unwrap();
        assert_eq!(clips.len(), 1);
        let clip = &clips[0];
        assert_eq!(clip.path, hades.join("foo.mp4"));
        assert_eq!(clip.name, "foo");
        assert_eq!(clip.game_name, "Hades");
        assert_eq!(clip.game_id, "folder:hades");
        assert_eq!(clip.duration_ms, 12_000);
        assert_eq!(clip.size_bytes, 8);
        assert!(clip.tags.is_empty());
        assert!(clip.tracks.is_empty());
        let modified = fs::metadata(&clip.path).unwrap().modified().unwrap();
        assert_eq!(
            clip.created_at,
            chrono::DateTime::<chrono::Utc>::from(modified).timestamp()
        );

        assert!(!lib.rescan(dir.path(), no_probe).unwrap());
    }

    #[test]
    fn rescan_reuses_existing_game_id_with_folder_name() {
        let dir = tempfile::tempdir().unwrap();
        let lib = Library::open_in_memory().unwrap();
        lib.add_clip(new_clip(dir.path(), "known", 1)).unwrap();
        fs::write(dir.path().join("Hades").join("dropped.MP4"), b"x").unwrap();
        assert!(lib.rescan(dir.path(), no_probe).unwrap());
        let clips = lib.list_clips().unwrap();
        assert_eq!(clips.len(), 2);
        assert!(clips.iter().all(|c| c.game_id == "steam:1145360"));
        let dropped = clips.iter().find(|c| c.name == "dropped").unwrap();
        assert_eq!(dropped.duration_ms, 0);
    }

    #[test]
    fn rescan_of_missing_clips_dir_fails_without_dropping_rows() {
        let dir = tempfile::tempdir().unwrap();
        let lib = Library::open_in_memory().unwrap();
        let added = lib.add_clip(new_clip(dir.path(), "a", 1)).unwrap();
        let missing = dir.path().join("unplugged");
        fs::remove_file(&added.path).unwrap();
        assert!(lib.rescan(&missing, no_probe).is_err());
        assert_eq!(lib.list_clips().unwrap(), vec![added]);
    }

    #[test]
    fn repoint_rewrites_paths_under_old_dir() {
        let dir = tempfile::tempdir().unwrap();
        let lib = Library::open_in_memory().unwrap();
        let old = dir.path().join("old");
        let new = dir.path().join("new");
        let mut c = new_clip(&old, "a", 1);
        c.thumbnail_path = Some(dir.path().join("thumbs").join("1.jpg"));
        let moved = lib.add_clip(c).unwrap();
        let elsewhere = lib
            .add_clip(new_clip(&dir.path().join("other"), "b", 2))
            .unwrap();

        lib.repoint(&old, &new).unwrap();

        let clip = lib.get(moved.id).unwrap();
        assert_eq!(clip.path, new.join("Hades").join("a.mp4"));
        assert_eq!(clip.thumbnail_path, moved.thumbnail_path);
        assert_eq!(lib.get(elsewhere.id).unwrap(), elsewhere);
    }
}
