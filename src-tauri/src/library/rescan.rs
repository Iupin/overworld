//! Reconciling the database with files on disk.

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use rusqlite::{params, Connection, OptionalExtension};

use super::db::{delete_unused_tags, insert_clip, path_text, Library, NewClip};
use super::imports::adopt_import;
use crate::types::ClipTrack;
use super::names::{is_recorder_temp, sanitize_file_name};
use crate::error::Result;

/// What a rescan learns about a clip file it adds.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct FileProbe {
    /// `None` if it could not be read (the clip is added with 0).
    pub duration_ms: Option<i64>,
    /// Titles of the clip's source audio tracks (an Overworld clip re-found on disk), in
    /// order; empty for none. Each becomes a track in the mix.
    pub track_titles: Vec<String>,
}

impl From<Option<i64>> for FileProbe {
    fn from(duration_ms: Option<i64>) -> Self {
        FileProbe {
            duration_ms,
            track_titles: Vec::new(),
        }
    }
}

impl Library {
    /// [`Library::rescan_probing`] with only durations (`probe`), adding no tracks.
    pub fn rescan(&self, clips_dir: &Path, probe: impl Fn(&Path) -> Option<i64>) -> Result<bool> {
        self.rescan_probing(clips_dir, |p| FileProbe::from(probe(p)))
    }

    /// Reconciles the database with the clips folder: rows whose file is gone are
    /// removed, and `.mp4` files in a first-level subfolder of `clips_dir` that have no
    /// row are added (`probe` supplies their duration and track titles); screenshots
    /// likewise (see `screenshots`). Returns whether anything changed.
    ///
    /// Fails, changing nothing, if `clips_dir` cannot be read, so an unplugged drive does
    /// not empty the library.
    pub fn rescan_probing(
        &self,
        clips_dir: &Path,
        probe: impl Fn(&Path) -> FileProbe,
    ) -> Result<bool> {
        let clips = self.rescan_clips(clips_dir, probe)?;
        // The clip part has committed: a failing screenshot part must not hide its changes
        // (the next rescan tries the screenshots again).
        let screenshots = self.rescan_screenshots(clips_dir).unwrap_or_else(|e| {
            crate::applog::warn(&format!("the screenshots of {} could not be rescanned: {e}", clips_dir.display()));
            false
        });
        Ok(clips || screenshots)
    }

    fn rescan_clips(&self, clips_dir: &Path, probe: impl Fn(&Path) -> FileProbe) -> Result<bool> {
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
        let listed: HashSet<String> = on_disk.iter().map(|f| path_key(&f.path)).collect();
        let (gone, present): (Vec<_>, Vec<_>) = known
            .into_iter()
            .partition(|(_, p)| is_gone(p, clips_dir, &listed));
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
        let mut changed = false;
        for (id, path) in &gone {
            // The row may have been renamed or repointed since the snapshot.
            changed |= tx.execute(
                "DELETE FROM clips WHERE id = ?1 AND path = ?2",
                params![id, path_text(path)],
            )? > 0;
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
            let id = insert_clip(
                &tx,
                &NewClip {
                    path: found.path.clone(),
                    game_id,
                    game_name,
                    name: found.stem,
                    created_at: found.created_at,
                    duration_ms: found.duration_ms,
                    size_bytes: found.size_bytes,
                    thumbnail_path: None,
                    tracks: found.tracks,
                },
            )?;
            // An imported clip found again keeps its origin (see `imports`).
            adopt_import(&tx, id, &found.path, found.size_bytes)?;
            changed = true;
        }
        delete_unused_tags(&tx)?;
        tx.commit()?;
        Ok(changed)
    }

    /// Rewrites clip, screenshot and thumbnail paths under `old_dir` to the same place under
    /// `new_dir`, after the clips folder has moved.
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
        let moved = |p: &Path| strip_prefix_ci(p, old_dir).map(|rest| new_dir.join(rest));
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
        super::screenshots::repoint_screenshots(&tx, moved)?;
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
    tracks: Vec<ClipTrack>,
}

impl ClipFile {
    /// `None` if the file vanished or cannot be read since it was listed.
    fn describe(self, probe: &impl Fn(&Path) -> FileProbe) -> Option<FoundClip> {
        let meta = fs::metadata(&self.path).ok()?;
        let stem = self.path.file_stem()?.to_string_lossy().into_owned();
        let created_at = meta
            .modified()
            .map(|t| chrono::DateTime::<chrono::Utc>::from(t).timestamp())
            .unwrap_or(0);
        let probed = probe(&self.path);
        let tracks = probed
            .track_titles
            .into_iter()
            .zip(1u32..)
            .map(|(label, index)| ClipTrack {
                index,
                label,
                in_mix: true,
            })
            .collect();
        Some(FoundClip {
            duration_ms: probed.duration_ms.unwrap_or(0),
            tracks,
            size_bytes: i64::try_from(meta.len()).unwrap_or(i64::MAX),
            created_at,
            stem,
            path: self.path,
            folder: self.folder,
        })
    }
}

/// `.mp4` files (any case) directly inside the first-level subfolders of `clips_dir`,
/// except the recorder's temporary files (see [`is_recorder_temp`]). Unreadable subfolders are skipped; an unreadable `clips_dir` is an error.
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
            if is_mp4 && !is_recorder_temp(&path) && path.is_file() {
                found.push(ClipFile {
                    path,
                    folder: folder.clone(),
                });
            }
        }
    }
    Ok(found)
}

/// The existing game whose name is `folder`, else one whose sanitized name (what its clip
/// folder is called) is `folder`, both compared case-insensitively; else
/// `folder:<lowercased folder>`.
pub(super) fn game_id_for_folder(conn: &Connection, folder: &str) -> Result<String> {
    let mut stmt = conn.prepare("SELECT id, name FROM games ORDER BY id")?;
    let games = stmt
        .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let wanted = folder.to_lowercase();
    let exact = games.iter().find(|(_, name)| name.to_lowercase() == wanted);
    let sanitized = || {
        games
            .iter()
            .find(|(_, name)| sanitize_file_name(name).to_lowercase() == wanted)
    };
    Ok(exact
        .or_else(sanitized)
        .map(|(id, _)| id.clone())
        .unwrap_or_else(|| format!("folder:{wanted}")))
}

/// Whether the row at `path` should be dropped: only rows under `clips_dir` (whose
/// listing just succeeded) that were not listed and are confirmed missing. A file whose
/// existence cannot be determined counts as present.
pub(super) fn is_gone(path: &Path, clips_dir: &Path, listed: &HashSet<String>) -> bool {
    strip_prefix_ci(path, clips_dir).is_some()
        && !listed.contains(&path_key(path))
        && matches!(path.try_exists(), Ok(false))
}

/// `path` relative to `dir`, comparing components case-insensitively as Windows does.
pub(super) fn strip_prefix_ci(path: &Path, dir: &Path) -> Option<PathBuf> {
    let mut rest = path.components();
    for want in dir.components() {
        let got = rest.next()?;
        let same = got.as_os_str().to_string_lossy().to_lowercase()
            == want.as_os_str().to_string_lossy().to_lowercase();
        if !same {
            return None;
        }
    }
    Some(rest.as_path().to_path_buf())
}

/// Windows paths compare case-insensitively.
pub(super) fn path_key(path: &Path) -> String {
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
    fn rescan_does_not_add_the_recorders_temporary_files() {
        let dir = tempfile::tempdir().unwrap();
        let lib = Library::open_in_memory().unwrap();
        let hades = dir.path().join("Hades");
        fs::create_dir_all(&hades).unwrap();
        fs::write(hades.join(".overworld-clip-4242-0.tmp.mp4"), b"x").unwrap();
        fs::write(hades.join(".overworld-remix-4242-1.tmp.mp4"), b"x").unwrap();
        fs::write(hades.join("real.mp4"), b"x").unwrap();
        assert!(lib.rescan(dir.path(), no_probe).unwrap());
        let names: Vec<String> = lib.list_clips().unwrap().into_iter().map(|c| c.name).collect();
        assert_eq!(names, ["real"]);
    }

    #[test]
    fn rescan_gives_a_refound_overworld_clip_its_tracks() {
        let dir = tempfile::tempdir().unwrap();
        let lib = Library::open_in_memory().unwrap();
        let hades = dir.path().join("Hades");
        fs::create_dir_all(&hades).unwrap();
        fs::write(hades.join("ours.mp4"), b"x").unwrap();
        fs::write(hades.join("other.mp4"), b"x").unwrap();
        let probe = |p: &Path| FileProbe {
            duration_ms: Some(30_000),
            track_titles: if p.ends_with("ours.mp4") {
                vec!["Game".into(), "Microphone".into()]
            } else {
                Vec::new()
            },
        };
        assert!(lib.rescan_probing(dir.path(), probe).unwrap());
        let clips = lib.list_clips().unwrap();
        let ours = clips.iter().find(|c| c.name == "ours").unwrap();
        let labels: Vec<(u32, &str, bool)> = ours
            .tracks
            .iter()
            .map(|t| (t.index, t.label.as_str(), t.in_mix))
            .collect();
        assert_eq!(labels, [(1, "Game", true), (2, "Microphone", true)]);
        assert_eq!(ours.duration_ms, 30_000);
        let other = clips.iter().find(|c| c.name == "other").unwrap();
        assert!(other.tracks.is_empty());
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

    #[test]
    fn rescan_keeps_rows_outside_clips_dir_even_if_file_missing() {
        let dir = tempfile::tempdir().unwrap();
        let lib = Library::open_in_memory().unwrap();
        let clips_dir = dir.path().join("clips");
        fs::create_dir_all(&clips_dir).unwrap();
        let outside = lib
            .add_clip(new_clip(&dir.path().join("offline share"), "a", 1))
            .unwrap();
        fs::remove_file(&outside.path).unwrap();
        assert!(!lib.rescan(&clips_dir, no_probe).unwrap());
        assert_eq!(lib.list_clips().unwrap(), vec![outside]);
    }

    #[test]
    fn rescan_does_not_delete_a_row_whose_path_changed_meanwhile() {
        let dir = tempfile::tempdir().unwrap();
        let lib = Library::open_in_memory().unwrap();
        let added = lib.add_clip(new_clip(dir.path(), "a", 1)).unwrap();
        fs::remove_file(&added.path).unwrap();
        // A dropped-in file makes rescan probe between its snapshot and its write.
        fs::write(dir.path().join("Hades").join("dropped.mp4"), b"x").unwrap();
        let renamed = dir.path().join("Hades").join("renamed.mp4");
        fs::write(&renamed, b"x").unwrap();
        lib.rescan(dir.path(), |_| {
            // Simulates a rename on another thread after the snapshot was taken.
            lib.conn()
                .execute(
                    "UPDATE clips SET path = ?1 WHERE id = ?2",
                    params![path_text(&renamed), added.id],
                )
                .unwrap();
            None
        })
        .unwrap();
        assert_eq!(lib.get(added.id).unwrap().path, renamed);
    }

    #[test]
    fn rescan_matches_games_by_sanitized_name_case_insensitively() {
        let dir = tempfile::tempdir().unwrap();
        let lib = Library::open_in_memory().unwrap();
        let mut ori = new_clip(&dir.path().join("elsewhere"), "known", 1);
        ori.game_id = "steam:1057090".into();
        ori.game_name = "Ori: Will of the Wisps".into();
        lib.add_clip(ori).unwrap();
        let folder = dir.path().join("clips").join("ori will of the wisps");
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join("dropped.mp4"), b"x").unwrap();

        assert!(lib.rescan(&dir.path().join("clips"), no_probe).unwrap());

        let dropped = lib
            .list_clips()
            .unwrap()
            .into_iter()
            .find(|c| c.name == "dropped")
            .unwrap();
        assert_eq!(dropped.game_id, "steam:1057090");
        assert_eq!(dropped.game_name, "Ori: Will of the Wisps");
    }

    #[test]
    fn rescan_prefers_exact_game_name_over_sanitized_match() {
        let dir = tempfile::tempdir().unwrap();
        let lib = Library::open_in_memory().unwrap();
        let mut colon = new_clip(&dir.path().join("a"), "x", 1);
        colon.game_id = "steam:1".into();
        colon.game_name = "Ori: Will".into();
        lib.add_clip(colon).unwrap();
        let mut plain = new_clip(&dir.path().join("b"), "y", 2);
        plain.game_id = "steam:2".into();
        plain.game_name = "Ori Will".into();
        lib.add_clip(plain).unwrap();
        let folder = dir.path().join("clips").join("Ori Will");
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join("dropped.mp4"), b"x").unwrap();

        assert!(lib.rescan(&dir.path().join("clips"), no_probe).unwrap());

        let dropped = lib
            .list_clips()
            .unwrap()
            .into_iter()
            .find(|c| c.name == "dropped")
            .unwrap();
        assert_eq!(dropped.game_id, "steam:2");
    }

    #[test]
    fn repoint_matches_old_dir_case_insensitively() {
        let dir = tempfile::tempdir().unwrap();
        let lib = Library::open_in_memory().unwrap();
        let old = dir.path().join("Old Clips");
        let new = dir.path().join("new");
        let mut c = new_clip(&old, "a", 1);
        c.thumbnail_path = Some(old.join(".thumbs").join("1.jpg"));
        let moved = lib.add_clip(c).unwrap();

        let old_other_case = PathBuf::from(path_text(&old).to_uppercase());
        lib.repoint(&old_other_case, &new).unwrap();

        let clip = lib.get(moved.id).unwrap();
        assert_eq!(clip.path, new.join("Hades").join("a.mp4"));
        assert_eq!(clip.thumbnail_path, Some(new.join(".thumbs").join("1.jpg")));
    }
}
