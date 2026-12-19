//! The SQLite clip database.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};

use rusqlite::{params, Connection, OptionalExtension, Row};

use super::names::{sanitize_file_name_or, unique_path};
use super::order::{upsert_game, GAME_ORDER};
use crate::error::{AppError, Result};
use crate::types::{Clip, ClipLoudness, ClipOrigin, ClipTrack, GameCount};

/// Longest tag (in chars) `normalize_tag` produces.
const MAX_TAG_CHARS: usize = 32;

/// `PRAGMA user_version` once all migrations have run.
const SCHEMA_VERSION: i64 = 5;

#[cfg(test)]
pub(super) const SCHEMA_V1_FOR_TESTS: &str = SCHEMA_V1;
#[cfg(test)]
pub(super) const SCHEMA_V2_FOR_TESTS: &str = SCHEMA_V2;
#[cfg(test)]
pub(super) const SCHEMA_V3_FOR_TESTS: &str = SCHEMA_V3;
#[cfg(test)]
pub(super) const SCHEMA_V4_FOR_TESTS: &str = SCHEMA_V4;

const SCHEMA_V1: &str = "
CREATE TABLE games (id TEXT PRIMARY KEY, name TEXT NOT NULL);
CREATE TABLE clips (
    id INTEGER PRIMARY KEY,
    path TEXT NOT NULL UNIQUE,
    game_id TEXT NOT NULL REFERENCES games(id),
    name TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    duration_ms INTEGER NOT NULL,
    size_bytes INTEGER NOT NULL,
    thumbnail_path TEXT
);
CREATE INDEX clips_game_id ON clips(game_id);
CREATE TABLE tags (id INTEGER PRIMARY KEY, name TEXT NOT NULL UNIQUE);
CREATE TABLE clip_tags (
    clip_id INTEGER NOT NULL REFERENCES clips(id) ON DELETE CASCADE,
    tag_id INTEGER NOT NULL REFERENCES tags(id) ON DELETE CASCADE,
    PRIMARY KEY (clip_id, tag_id)
);
CREATE INDEX clip_tags_tag_id ON clip_tags(tag_id);
CREATE TABLE clip_tracks (
    clip_id INTEGER NOT NULL REFERENCES clips(id) ON DELETE CASCADE,
    idx INTEGER NOT NULL,
    label TEXT NOT NULL,
    in_mix INTEGER NOT NULL,
    PRIMARY KEY (clip_id, idx)
);
";

/// Version 2: where an imported clip came from (`clips.origin`), and a record of every
/// imported source file (`imports`) so a new import skips it, also once the clip was deleted
/// (its `clip_id` then becomes NULL; the record stays). `dest_path` follows the clip's path
/// through renames and folder moves, so a rescan that finds the file again after its row was
/// dropped recognises it (see `library::imports`).
const SCHEMA_V2: &str = "
ALTER TABLE clips ADD COLUMN origin TEXT;
CREATE TABLE imports (
    id INTEGER PRIMARY KEY,
    source_kind TEXT NOT NULL,
    source_key TEXT NOT NULL,
    source_name TEXT NOT NULL,
    source_path TEXT NOT NULL,
    size INTEGER NOT NULL,
    mtime INTEGER NOT NULL,
    clip_id INTEGER REFERENCES clips(id) ON DELETE SET NULL,
    dest_path TEXT NOT NULL,
    imported_at INTEGER NOT NULL,
    UNIQUE (source_kind, source_key)
);
CREATE INDEX imports_clip_id ON imports(clip_id);
CREATE INDEX imports_source_name ON imports(source_name, size, mtime);
CREATE TRIGGER imports_follow_clip_path AFTER UPDATE OF path ON clips
BEGIN
    UPDATE imports SET dest_path = NEW.path WHERE clip_id = NEW.id;
END;
";

/// Version 3: whether the clip's mixed track is normalised (see `loudness`), and its
/// integrated loudness before and after (LUFS; NULL for a clip without sound). Every clip of
/// an older library is not normalised.
const SCHEMA_V3: &str = "
ALTER TABLE clips ADD COLUMN loudness_normalised INTEGER NOT NULL DEFAULT 0;
ALTER TABLE clips ADD COLUMN loudness_before REAL;
ALTER TABLE clips ADD COLUMN loudness_after REAL;
";

/// Version 4: favourite clips (`clips.favourite`), and the user's order of the games in the
/// sidebar (`games.position`, NULL for a game never ordered: until the user orders them, and
/// for a game seen for the first time). Every clip of an older library is no favourite.
const SCHEMA_V4: &str = "
ALTER TABLE clips ADD COLUMN favourite INTEGER NOT NULL DEFAULT 0;
ALTER TABLE games ADD COLUMN position INTEGER;
";

/// Version 5: screenshots as library items, in a table of their own so nothing that works on
/// clips (normalisation, thumbnails by FFmpeg, trims, the Editor, imports) ever sees one (see
/// `screenshots`). `game_id` is the games table's text id, as for clips. Ids are never reused
/// (`AUTOINCREMENT`): an id the UI or a thumbnail in the making still holds never names
/// another screenshot.
const SCHEMA_V5: &str = "
CREATE TABLE screenshots (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    path TEXT NOT NULL UNIQUE,
    game_id TEXT NOT NULL REFERENCES games(id),
    name TEXT NOT NULL,
    created_at INTEGER NOT NULL,
    size_bytes INTEGER NOT NULL,
    width INTEGER NOT NULL DEFAULT 0,
    height INTEGER NOT NULL DEFAULT 0,
    thumbnail_path TEXT,
    favourite INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX screenshots_game_id ON screenshots(game_id);
";

const SELECT_CLIP: &str = "SELECT c.id, c.path, c.game_id, g.name, c.name, c.created_at, \
     c.duration_ms, c.size_bytes, c.thumbnail_path, c.origin, \
     c.loudness_normalised, c.loudness_before, c.loudness_after, c.favourite \
     FROM clips c JOIN games g ON g.id = c.game_id";

/// A clip to be added to the library, as saved by the recorder.
#[derive(Debug, Clone, PartialEq)]
pub struct NewClip {
    pub path: PathBuf,
    pub game_id: String,
    pub game_name: String,
    pub name: String,
    pub created_at: i64,
    pub duration_ms: i64,
    pub size_bytes: i64,
    pub thumbnail_path: Option<PathBuf>,
    pub tracks: Vec<ClipTrack>,
}

/// The new file of a clip whose file was replaced (see [`Library::replace_clip_file`]).
#[derive(Debug, Clone, PartialEq)]
pub struct ReplacedFile {
    pub path: PathBuf,
    pub name: String,
    pub duration_ms: i64,
    pub size_bytes: i64,
    pub thumbnail_path: Option<PathBuf>,
    pub tracks: Vec<ClipTrack>,
    /// The new file's loudness state: a trim passes the clip's own on (its mix is copied),
    /// an exported edit brings its own.
    pub loudness: Option<ClipLoudness>,
}

/// The saved clips, their tags and audio tracks.
pub struct Library {
    conn: Mutex<Connection>,
}

impl Library {
    /// Opens (creating if needed) the database file and runs migrations.
    pub fn open(db_file: &Path) -> Result<Self> {
        Self::init(Connection::open(db_file)?)
    }

    /// An empty database that lives only as long as the `Library`.
    pub fn open_in_memory() -> Result<Self> {
        Self::init(Connection::open_in_memory()?)
    }

    fn init(mut conn: Connection) -> Result<Self> {
        conn.pragma_update(None, "foreign_keys", true)?;
        migrate(&mut conn)?;
        Ok(Self {
            conn: Mutex::new(conn),
        })
    }

    /// The connection. A panic while it was held cannot leave it mid-transaction (an
    /// unfinished transaction rolls back on drop), so a poisoned lock is still usable.
    pub(super) fn conn(&self) -> MutexGuard<'_, Connection> {
        self.conn
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    pub fn add_clip(&self, c: NewClip) -> Result<Clip> {
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        let id = insert_clip(&tx, &c)?;
        tx.commit()?;
        get_clip(&conn, id)
    }

    /// Adds a clip and gives it `tags` (normalised and de-duplicated, as [`Library::set_tags`]
    /// does) in one transaction: nothing is added if either part fails. For an edited clip
    /// that inherits its source's tags.
    pub fn add_clip_with_tags(&self, c: NewClip, tags: &[String]) -> Result<Clip> {
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        let id = insert_clip(&tx, &c)?;
        insert_tags(&tx, id, tags)?;
        tx.commit()?;
        get_clip(&conn, id)
    }

    /// Points the clip at a new file that replaced its old one (an edit exported over it):
    /// path, name, duration, size, thumbnail and tracks change; id, game, creation time and
    /// tags stay. The old thumbnail is deleted once the change has committed, unless it is
    /// the new one.
    pub fn replace_clip_file(&self, id: i64, file: ReplacedFile) -> Result<Clip> {
        let mut conn = self.conn();
        let old = get_clip(&conn, id)?;
        let tx = conn.transaction()?;
        write_replacement(&tx, id, &file)?;
        tx.commit()?;
        drop_old_thumbnail(&old, &file);
        get_clip(&conn, id)
    }

    /// Clip `keep` takes over clip `from`'s file (path, name, duration, size, thumbnail and
    /// tracks) and `from` is removed, in one transaction; `keep`'s id, game, creation time
    /// and tags stay. For an exported edit that was first added as a clip of its own and
    /// then replaces its original. `keep`'s old thumbnail is deleted once committed.
    pub fn take_over(&self, keep: i64, from: i64) -> Result<Clip> {
        let mut conn = self.conn();
        let old = get_clip(&conn, keep)?;
        let source = get_clip(&conn, from)?;
        let file = ReplacedFile {
            path: source.path,
            name: source.name,
            duration_ms: source.duration_ms,
            size_bytes: source.size_bytes,
            thumbnail_path: source.thumbnail_path,
            tracks: source.tracks,
            loudness: source.loudness,
        };
        let tx = conn.transaction()?;
        tx.execute("DELETE FROM clips WHERE id = ?1", [from])?;
        write_replacement(&tx, keep, &file)?;
        tx.commit()?;
        drop_old_thumbnail(&old, &file);
        get_clip(&conn, keep)
    }

    /// The clip with `id`; `InvalidInput` if there is none.
    pub fn get(&self, id: i64) -> Result<Clip> {
        get_clip(&self.conn(), id)
    }

    /// All clips, newest first, each with its tags sorted and tracks in index order.
    pub fn list_clips(&self) -> Result<Vec<Clip>> {
        let conn = self.conn();
        let mut stmt = conn.prepare(&format!(
            "{SELECT_CLIP} ORDER BY c.created_at DESC, c.id DESC"
        ))?;
        let clips = stmt
            .query_map([], clip_from_row)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        clips
            .into_iter()
            .map(|clip| with_details(&conn, clip))
            .collect()
    }

    /// Clips that lack a thumbnail or a duration (added by a rescan while FFmpeg was
    /// missing, or whose thumbnail was never made), newest first.
    pub fn clips_missing_media(&self) -> Result<Vec<Clip>> {
        Ok(self
            .list_clips()?
            .into_iter()
            .filter(|c| c.thumbnail_path.is_none() || c.duration_ms == 0)
            .collect())
    }

    /// Fills in what clip `id` lacks and nothing else: the duration if it is 0, the source
    /// tracks (from `track_titles`, all in the mix) if it has none, the thumbnail if it has
    /// none. Returns whether anything changed.
    pub fn fill_missing_media(
        &self,
        id: i64,
        duration_ms: Option<i64>,
        track_titles: &[String],
        thumbnail: Option<&Path>,
    ) -> Result<bool> {
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        let mut changed = tx.execute(
            "UPDATE clips SET \
             duration_ms = CASE WHEN duration_ms = 0 AND ?1 IS NOT NULL THEN ?1 ELSE duration_ms END, \
             thumbnail_path = COALESCE(thumbnail_path, ?2) \
             WHERE id = ?3 AND ((duration_ms = 0 AND ?1 IS NOT NULL) OR (thumbnail_path IS NULL AND ?2 IS NOT NULL))",
            params![duration_ms, thumbnail.map(path_text), id],
        )? > 0;
        let has_tracks: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM clip_tracks WHERE clip_id = ?1)",
            [id],
            |r| r.get(0),
        )?;
        if !has_tracks {
            for (label, index) in track_titles.iter().zip(1u32..) {
                tx.execute(
                    "INSERT INTO clip_tracks (clip_id, idx, label, in_mix) VALUES (?1, ?2, ?3, 1)",
                    params![id, index, label],
                )?;
                changed = true;
            }
        }
        tx.commit()?;
        Ok(changed)
    }

    /// Games that have at least one clip or screenshot, with how many of each, in the user's
    /// order (see `order`; by name until the user orders them).
    pub fn list_games(&self) -> Result<Vec<GameCount>> {
        let conn = self.conn();
        let mut stmt = conn.prepare(&format!(
            "SELECT g.id, g.name, \
             (SELECT COUNT(*) FROM clips c WHERE c.game_id = g.id), \
             (SELECT COUNT(*) FROM screenshots s WHERE s.game_id = g.id) \
             FROM games g \
             WHERE EXISTS (SELECT 1 FROM clips c WHERE c.game_id = g.id) \
             OR EXISTS (SELECT 1 FROM screenshots s WHERE s.game_id = g.id) \
             ORDER BY {GAME_ORDER}"
        ))?;
        let games = stmt
            .query_map([], |r| {
                Ok(GameCount {
                    game_id: r.get(0)?,
                    game_name: r.get(1)?,
                    clips: r.get(2)?,
                    screenshots: r.get(3)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(games)
    }

    /// Tags on at least one clip, sorted.
    pub fn list_tags(&self) -> Result<Vec<String>> {
        let conn = self.conn();
        let mut stmt = conn.prepare(
            "SELECT DISTINCT t.name FROM tags t JOIN clip_tags ct ON ct.tag_id = t.id ORDER BY t.name",
        )?;
        let tags = stmt
            .query_map([], |r| r.get(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(tags)
    }

    /// Renames the clip's file to the sanitized `new_name` (numbered if taken), then its
    /// row. The row is left unchanged if the file cannot be renamed.
    pub fn rename_clip(&self, id: i64, new_name: &str) -> Result<Clip> {
        let conn = self.conn();
        let clip = get_clip(&conn, id)?;
        let (target, name) = rename_target(&clip.path, new_name, "mp4", "Clip")?;
        let moved = target != clip.path;
        if moved {
            fs::rename(&clip.path, &target)?;
        }
        let updated = conn.execute(
            "UPDATE clips SET path = ?1, name = ?2 WHERE id = ?3",
            params![path_text(&target), name, id],
        );
        if let Err(e) = updated {
            if moved {
                // Best effort: put the file back so it still matches the row.
                let _ = fs::rename(&target, &clip.path);
            }
            return Err(e.into());
        }
        get_clip(&conn, id)
    }

    /// Replaces the clip's tags with the normalized, de-duplicated `tags`.
    pub fn set_tags(&self, id: i64, tags: &[String]) -> Result<Clip> {
        let mut conn = self.conn();
        get_clip(&conn, id)?;
        let tx = conn.transaction()?;
        tx.execute("DELETE FROM clip_tags WHERE clip_id = ?1", [id])?;
        insert_tags(&tx, id, tags)?;
        delete_unused_tags(&tx)?;
        tx.commit()?;
        get_clip(&conn, id)
    }

    /// Records clip `id`'s loudness state (`None`: not normalised) and, if given, its file's
    /// new size; nothing else changes (its creation time stays). For the normalisation job.
    pub fn set_loudness(&self, id: i64, loudness: Option<ClipLoudness>, size_bytes: Option<i64>) -> Result<Clip> {
        let conn = self.conn();
        let changed = conn.execute(
            "UPDATE clips SET loudness_normalised = ?1, loudness_before = ?2, loudness_after = ?3, \
             size_bytes = COALESCE(?4, size_bytes) WHERE id = ?5",
            params![
                loudness.is_some(),
                loudness.and_then(|l| l.before_lufs),
                loudness.and_then(|l| l.after_lufs),
                size_bytes,
                id
            ],
        )?;
        if changed == 0 {
            return Err(AppError::InvalidInput(format!("no clip with id {id}")));
        }
        get_clip(&conn, id)
    }

    /// Makes clip `id` a favourite or no longer one; nothing else changes.
    pub fn set_favourite(&self, id: i64, favourite: bool) -> Result<Clip> {
        let conn = self.conn();
        let changed = conn.execute("UPDATE clips SET favourite = ?1 WHERE id = ?2", params![favourite, id])?;
        if changed == 0 {
            return Err(AppError::InvalidInput(format!("no clip with id {id}")));
        }
        get_clip(&conn, id)
    }

    /// Sets which source tracks are in the clip's mix. `remix` rebuilds the file's mix
    /// track from the clip's path, the labels of all its tracks in index order, and the
    /// requested indices, and says whether it normalised the new mix (its loudness, or
    /// `None`); the rows change only if it succeeds.
    pub fn set_mix(
        &self,
        id: i64,
        tracks: &[u32],
        remix: impl Fn(&Path, &[String], &[u32]) -> Result<Option<ClipLoudness>>,
    ) -> Result<Clip> {
        let clip = self.get(id)?;
        if let Some(bad) = tracks
            .iter()
            .find(|i| !clip.tracks.iter().any(|t| t.index == **i))
        {
            return Err(AppError::InvalidInput(format!(
                "clip {id} has no audio track {bad}"
            )));
        }
        let labels: Vec<String> = clip.tracks.iter().map(|t| t.label.clone()).collect();

        // The remix runs ffmpeg, so the lock is not held meanwhile.
        let loudness = remix(&clip.path, &labels, tracks)?;
        // The rewritten file's size (the UI versions the clip's media URLs with it).
        let size = fs::metadata(&clip.path).map_or(clip.size_bytes, |m| i64::try_from(m.len()).unwrap_or(i64::MAX));

        let mut conn = self.conn();
        let tx = conn.transaction()?;
        tx.execute(
            "UPDATE clips SET size_bytes = ?1, loudness_normalised = ?2, loudness_before = ?3, \
             loudness_after = ?4 WHERE id = ?5",
            params![
                size,
                loudness.is_some(),
                loudness.and_then(|l| l.before_lufs),
                loudness.and_then(|l| l.after_lufs),
                id
            ],
        )?;
        for track in &clip.tracks {
            tx.execute(
                "UPDATE clip_tracks SET in_mix = ?1 WHERE clip_id = ?2 AND idx = ?3",
                params![tracks.contains(&track.index), id, track.index],
            )?;
        }
        tx.commit()?;
        get_clip(&conn, id)
    }

    /// Sends the clip's file to the Recycle Bin, deletes its thumbnail and removes its row.
    pub fn delete_clip(&self, id: i64) -> Result<()> {
        self.delete_clip_with(id, move_to_recycle_bin)
    }

    /// `delete_clip` with the file-removal step supplied, so tests need not use the
    /// real Recycle Bin. Nothing changes if the file's existence cannot be determined or
    /// `remove_file` fails; the thumbnail goes only once the row removal has committed.
    pub(crate) fn delete_clip_with(
        &self,
        id: i64,
        remove_file: impl FnOnce(&Path) -> Result<()>,
    ) -> Result<()> {
        let clip = self.get(id)?;
        if clip.path.try_exists()? {
            remove_file(&clip.path)?;
        }
        {
            let mut conn = self.conn();
            let tx = conn.transaction()?;
            // An imported clip deleted by the user: its record stays (a new import skips the
            // source) but no longer names a place, so no later file there is taken for it.
            tx.execute("UPDATE imports SET dest_path = '' WHERE clip_id = ?1", [id])?;
            tx.execute("DELETE FROM clips WHERE id = ?1", [id])?;
            delete_unused_tags(&tx)?;
            tx.commit()?;
        }
        if let Some(thumbnail) = &clip.thumbnail_path {
            // The clip itself is gone; a thumbnail that cannot be deleted is only litter.
            let _ = fs::remove_file(thumbnail);
        }
        Ok(())
    }

    /// Points the clip or screenshot stored at `from` (compared case-insensitively) at `to`,
    /// after its file has moved there. No clip or screenshot at `from` is not an error.
    pub fn repoint_file(&self, from: &Path, to: &Path) -> Result<()> {
        let conn = self.conn();
        if let Some(id) = clip_id_at(&conn, from)? {
            conn.execute(
                "UPDATE clips SET path = ?1 WHERE id = ?2",
                params![path_text(to), id],
            )?;
        } else if let Some(id) = row_id_at(&conn, "screenshots", from)? {
            conn.execute(
                "UPDATE screenshots SET path = ?1 WHERE id = ?2",
                params![path_text(to), id],
            )?;
        }
        Ok(())
    }

    /// For the save flow, when a rescan added the saved file before the save could: if the
    /// clip at `c.path` has no tracks, it gets `c`'s game, tracks and duration, and `c`'s
    /// thumbnail if it has none. Its name, tags and file are kept. Returns the clip, or
    /// `None` if no clip has that path.
    pub fn complete_saved_clip(&self, c: &NewClip) -> Result<Option<Clip>> {
        let mut conn = self.conn();
        let Some(id) = clip_id_at(&conn, &c.path)? else {
            return Ok(None);
        };
        let has_tracks: bool = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM clip_tracks WHERE clip_id = ?1)",
            [id],
            |r| r.get(0),
        )?;
        if !has_tracks {
            let tx = conn.transaction()?;
            upsert_game(&tx, &c.game_id, &c.game_name)?;
            tx.execute(
                "UPDATE clips SET game_id = ?1, duration_ms = ?2, \
                 thumbnail_path = COALESCE(thumbnail_path, ?3) WHERE id = ?4",
                params![
                    c.game_id,
                    c.duration_ms,
                    c.thumbnail_path.as_deref().map(path_text),
                    id
                ],
            )?;
            for track in &c.tracks {
                tx.execute(
                    "INSERT INTO clip_tracks (clip_id, idx, label, in_mix) VALUES (?1, ?2, ?3, ?4)",
                    params![id, track.index, track.label, track.in_mix],
                )?;
            }
            tx.commit()?;
        }
        get_clip(&conn, id).map(Some)
    }
}

/// Where a library file at `path` goes when renamed to `new_name`, and its new name: the
/// sanitized name (`fallback` if nothing is left of it) in the same folder with the same
/// extension (`default_ext` if it has none),
/// numbered (` (2)`, ...) if taken by another file; the file itself does not count as taken,
/// so its current name (or a case-only change) gets no number. Fails for a missing file even
/// when the name would not change.
pub(super) fn rename_target(
    path: &Path,
    new_name: &str,
    default_ext: &str,
    fallback: &str,
) -> Result<(PathBuf, String)> {
    fs::metadata(path)?;
    let dir = path
        .parent()
        .ok_or_else(|| AppError::InvalidInput(format!("path has no folder: {}", path.display())))?;
    let ext = path
        .extension()
        .map_or_else(|| default_ext.into(), |e| e.to_string_lossy());
    let stem = sanitize_file_name_or(new_name, fallback);
    let target = unique_path(dir, &stem, &ext, |p| {
        !p.as_os_str().eq_ignore_ascii_case(path.as_os_str()) && p.exists()
    });
    let name = target
        .file_stem()
        .map_or(stem.clone(), |s| s.to_string_lossy().into_owned());
    Ok((target, name))
}

/// The id of the clip stored at `path`: an exact match, else a case-insensitive one (Windows
/// paths ignore case).
fn clip_id_at(conn: &Connection, path: &Path) -> Result<Option<i64>> {
    row_id_at(conn, "clips", path)
}

/// The id of the row of `table` (`clips` or `screenshots`) stored at `path`, as
/// [`clip_id_at`] finds it.
pub(super) fn row_id_at(conn: &Connection, table: &str, path: &Path) -> Result<Option<i64>> {
    let text = path_text(path);
    let exact = conn
        .query_row(&format!("SELECT id FROM {table} WHERE path = ?1"), [&text], |r| {
            r.get(0)
        })
        .optional()?;
    if exact.is_some() {
        return Ok(exact);
    }
    let wanted = text.to_lowercase();
    let mut stmt = conn.prepare(&format!("SELECT id, path FROM {table}"))?;
    let rows = stmt.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))?;
    for row in rows {
        let (id, stored) = row?;
        if stored.to_lowercase() == wanted {
            return Ok(Some(id));
        }
    }
    Ok(None)
}

/// Trims, strips leading `#`, collapses inner whitespace, lowercases and cuts to 32 chars.
/// `None` if nothing is left.
pub fn normalize_tag(raw: &str) -> Option<String> {
    let collapsed = raw
        .trim()
        .trim_start_matches('#')
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase();
    let cut: String = collapsed.chars().take(MAX_TAG_CHARS).collect();
    let tag = cut.trim_end();
    (!tag.is_empty()).then(|| tag.to_string())
}

fn migrate(conn: &mut Connection) -> Result<()> {
    let version: i64 = conn.pragma_query_value(None, "user_version", |r| r.get(0))?;
    // Each step in its own transaction: a failed step leaves the database at the version
    // before it, still usable.
    for (step, schema) in [(1, SCHEMA_V1), (2, SCHEMA_V2), (3, SCHEMA_V3), (4, SCHEMA_V4), (SCHEMA_VERSION, SCHEMA_V5)] {
        if version < step {
            let tx = conn.transaction()?;
            tx.execute_batch(schema)?;
            tx.pragma_update(None, "user_version", step)?;
            tx.commit()?;
        }
    }
    Ok(())
}

fn move_to_recycle_bin(path: &Path) -> Result<()> {
    crate::recycle_bin::move_to_recycle_bin(path)
}

/// How paths are stored in the database.
pub(super) fn path_text(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

/// Inserts (or renames) the clip's game, the clip and its tracks; returns the clip id.
pub(super) fn insert_clip(conn: &Connection, c: &NewClip) -> Result<i64> {
    upsert_game(conn, &c.game_id, &c.game_name)?;
    conn.execute(
        "INSERT INTO clips (path, game_id, name, created_at, duration_ms, size_bytes, thumbnail_path) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![
            path_text(&c.path),
            c.game_id,
            c.name,
            c.created_at,
            c.duration_ms,
            c.size_bytes,
            c.thumbnail_path.as_deref().map(path_text),
        ],
    )?;
    let id = conn.last_insert_rowid();
    for track in &c.tracks {
        conn.execute(
            "INSERT INTO clip_tracks (clip_id, idx, label, in_mix) VALUES (?1, ?2, ?3, ?4)",
            params![id, track.index, track.label, track.in_mix],
        )?;
    }
    Ok(id)
}

/// Gives clip `id` the normalized, de-duplicated `tags` (in addition to any it has).
fn insert_tags(conn: &Connection, id: i64, tags: &[String]) -> Result<()> {
    let mut names: Vec<String> = tags.iter().filter_map(|t| normalize_tag(t)).collect();
    names.sort();
    names.dedup();
    for name in &names {
        conn.execute(
            "INSERT INTO tags (name) VALUES (?1) ON CONFLICT(name) DO NOTHING",
            [name],
        )?;
        conn.execute(
            "INSERT INTO clip_tags (clip_id, tag_id) SELECT ?1, id FROM tags WHERE name = ?2",
            params![id, name],
        )?;
    }
    Ok(())
}

pub(super) fn delete_unused_tags(conn: &Connection) -> Result<()> {
    conn.execute(
        "DELETE FROM tags WHERE id NOT IN (SELECT tag_id FROM clip_tags)",
        [],
    )?;
    Ok(())
}

/// Writes `file` into clip `id`'s row and replaces its tracks.
fn write_replacement(tx: &rusqlite::Transaction, id: i64, file: &ReplacedFile) -> Result<()> {
    tx.execute(
        "UPDATE clips SET path = ?1, name = ?2, duration_ms = ?3, size_bytes = ?4, \
         thumbnail_path = ?5, loudness_normalised = ?6, loudness_before = ?7, loudness_after = ?8 \
         WHERE id = ?9",
        params![
            path_text(&file.path),
            file.name,
            file.duration_ms,
            file.size_bytes,
            file.thumbnail_path.as_deref().map(path_text),
            file.loudness.is_some(),
            file.loudness.and_then(|l| l.before_lufs),
            file.loudness.and_then(|l| l.after_lufs),
            id
        ],
    )?;
    tx.execute("DELETE FROM clip_tracks WHERE clip_id = ?1", [id])?;
    for track in &file.tracks {
        tx.execute(
            "INSERT INTO clip_tracks (clip_id, idx, label, in_mix) VALUES (?1, ?2, ?3, ?4)",
            params![id, track.index, track.label, track.in_mix],
        )?;
    }
    Ok(())
}

/// After a committed replacement: the old thumbnail goes unless it is the new one.
fn drop_old_thumbnail(old: &Clip, file: &ReplacedFile) {
    if let Some(thumbnail) = &old.thumbnail_path {
        if Some(thumbnail) != file.thumbnail_path.as_ref() {
            let _ = fs::remove_file(thumbnail);
        }
    }
}

pub(super) fn get_clip(conn: &Connection, id: i64) -> Result<Clip> {
    let clip = conn
        .query_row(
            &format!("{SELECT_CLIP} WHERE c.id = ?1"),
            [id],
            clip_from_row,
        )
        .optional()?
        .ok_or_else(|| AppError::InvalidInput(format!("no clip with id {id}")))?;
    with_details(conn, clip)
}

/// A clip row without its tags and tracks.
fn clip_from_row(r: &Row) -> rusqlite::Result<Clip> {
    Ok(Clip {
        id: r.get(0)?,
        path: PathBuf::from(r.get::<_, String>(1)?),
        game_id: r.get(2)?,
        game_name: r.get(3)?,
        name: r.get(4)?,
        created_at: r.get(5)?,
        duration_ms: r.get(6)?,
        size_bytes: r.get(7)?,
        thumbnail_path: r.get::<_, Option<String>>(8)?.map(PathBuf::from),
        tags: Vec::new(),
        tracks: Vec::new(),
        origin: r.get::<_, Option<String>>(9)?.as_deref().and_then(ClipOrigin::parse),
        loudness: r.get::<_, bool>(10)?.then_some(ClipLoudness {
            before_lufs: r.get(11)?,
            after_lufs: r.get(12)?,
        }),
        favourite: r.get(13)?,
    })
}

/// Fills in the clip's tags (sorted) and tracks (by index).
fn with_details(conn: &Connection, mut clip: Clip) -> Result<Clip> {
    let mut tags = conn.prepare_cached(
        "SELECT t.name FROM tags t JOIN clip_tags ct ON ct.tag_id = t.id \
         WHERE ct.clip_id = ?1 ORDER BY t.name",
    )?;
    clip.tags = tags
        .query_map([clip.id], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    let mut tracks = conn.prepare_cached(
        "SELECT idx, label, in_mix FROM clip_tracks WHERE clip_id = ?1 ORDER BY idx",
    )?;
    clip.tracks = tracks
        .query_map([clip.id], |r| {
            Ok(ClipTrack {
                index: r.get(0)?,
                label: r.get(1)?,
                in_mix: r.get(2)?,
            })
        })?
        .collect::<rusqlite::Result<_>>()?;
    Ok(clip)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    #[test]
    fn missing_media_is_filled_in_and_nothing_else() {
        let dir = tempfile::tempdir().unwrap();
        let lib = Library::open_in_memory().unwrap();
        let mut bare = new_clip(dir.path(), "bare", 1);
        bare.duration_ms = 0;
        bare.thumbnail_path = None;
        bare.tracks = Vec::new();
        let bare = lib.add_clip(bare).unwrap();
        let mut full = new_clip(dir.path(), "full", 2);
        full.thumbnail_path = Some(dir.path().join("full.jpg"));
        let full = lib.add_clip(full).unwrap();
        let missing: Vec<i64> = lib.clips_missing_media().unwrap().iter().map(|c| c.id).collect();
        assert_eq!(missing, [bare.id]);

        let thumb = dir.path().join("bare.jpg");
        let titles = vec!["Game".to_string(), "Microphone".to_string()];
        assert!(lib.fill_missing_media(bare.id, Some(12_000), &titles, Some(&thumb)).unwrap());
        let filled = lib.get(bare.id).unwrap();
        assert_eq!(filled.duration_ms, 12_000);
        assert_eq!(filled.thumbnail_path, Some(thumb.clone()));
        assert_eq!(filled.tracks.iter().map(|t| (t.index, t.label.as_str(), t.in_mix)).collect::<Vec<_>>(), [(1, "Game", true), (2, "Microphone", true)]);
        assert!(lib.clips_missing_media().unwrap().is_empty());
        // A second fill changes nothing; a full clip keeps its own values.
        assert!(!lib.fill_missing_media(bare.id, Some(1), &titles, Some(&dir.path().join("x.jpg"))).unwrap());
        assert!(!lib.fill_missing_media(full.id, Some(1), &[], Some(&dir.path().join("x.jpg"))).unwrap());
        assert_eq!(lib.get(full.id).unwrap(), full);
        assert_eq!(lib.get(bare.id).unwrap(), filled);
    }
    use std::cell::RefCell;
    use std::fs;

    pub(in crate::library) fn track(index: u32, label: &str) -> ClipTrack {
        ClipTrack {
            index,
            label: label.into(),
            in_mix: true,
        }
    }

    /// Creates `<dir>\Hades\<stem>.mp4` and a `NewClip` pointing at it.
    pub(crate) fn new_clip(dir: &Path, stem: &str, created_at: i64) -> NewClip {
        let game_dir = dir.join("Hades");
        fs::create_dir_all(&game_dir).unwrap();
        let path = game_dir.join(format!("{stem}.mp4"));
        fs::write(&path, b"video").unwrap();
        NewClip {
            path,
            game_id: "steam:1145360".into(),
            game_name: "Hades".into(),
            name: stem.into(),
            created_at,
            duration_ms: 30_000,
            size_bytes: 5,
            thumbnail_path: None,
            tracks: vec![],
        }
    }

    fn tags(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    fn remove_test_file(path: &Path) -> Result<()> {
        fs::remove_file(path)?;
        Ok(())
    }

    #[test]
    fn repoint_file_moves_one_row_ignoring_case() {
        let dir = tempfile::tempdir().unwrap();
        let lib = Library::open_in_memory().unwrap();
        let a = lib.add_clip(new_clip(dir.path(), "a", 100)).unwrap();
        let b = lib.add_clip(new_clip(dir.path(), "b", 200)).unwrap();
        let upper = PathBuf::from(a.path.to_string_lossy().to_uppercase());
        let to = dir.path().join("Elsewhere").join("a.mp4");
        lib.repoint_file(&upper, &to).unwrap();
        assert_eq!(lib.get(a.id).unwrap().path, to);
        assert_eq!(lib.get(b.id).unwrap().path, b.path);
        // No clip at the path: nothing changes, no error.
        lib.repoint_file(&dir.path().join("none.mp4"), &to).unwrap();
        assert_eq!(lib.list_clips().unwrap().len(), 2);
    }

    #[test]
    fn complete_saved_clip_fills_a_rescanned_row_once() {
        let dir = tempfile::tempdir().unwrap();
        let lib = Library::open_in_memory().unwrap();
        // What a rescan inserts: folder-derived game, no tracks, no duration.
        let mut scanned = new_clip(dir.path(), "a", 100);
        scanned.game_id = "folder:hades".into();
        scanned.duration_ms = 0;
        let row = lib.add_clip(scanned.clone()).unwrap();
        lib.set_tags(row.id, &tags(&["boss"])).unwrap();

        let mut saved = new_clip(dir.path(), "a", 100);
        saved.thumbnail_path = Some(dir.path().join("a.jpg"));
        saved.tracks = vec![track(1, "Game"), track(2, "Microphone")];
        let filled = lib.complete_saved_clip(&saved).unwrap().unwrap();
        assert_eq!(filled.id, row.id);
        assert_eq!(filled.game_id, "steam:1145360");
        assert_eq!(filled.game_name, "Hades");
        assert_eq!(filled.duration_ms, 30_000);
        assert_eq!(filled.thumbnail_path, saved.thumbnail_path);
        assert_eq!(filled.tracks, saved.tracks);
        assert_eq!(filled.tags, tags(&["boss"]));

        // A row that already has tracks is returned unchanged.
        let mut other = saved.clone();
        other.tracks = vec![track(1, "System sound")];
        let again = lib.complete_saved_clip(&other).unwrap().unwrap();
        assert_eq!(again, filled);

        assert_eq!(
            lib.complete_saved_clip(&new_clip(dir.path(), "missing", 1))
                .unwrap(),
            None
        );
    }

    #[test]
    fn add_then_list_returns_clip_with_empty_tags() {
        let dir = tempfile::tempdir().unwrap();
        let lib = Library::open_in_memory().unwrap();
        let added = lib.add_clip(new_clip(dir.path(), "a", 100)).unwrap();
        let clips = lib.list_clips().unwrap();
        assert_eq!(clips, vec![added.clone()]);
        assert_eq!(added.name, "a");
        assert_eq!(added.game_name, "Hades");
        assert_eq!(added.duration_ms, 30_000);
        assert!(added.tags.is_empty());
        assert!(added.tracks.is_empty());
    }

    #[test]
    fn list_clips_is_newest_first() {
        let dir = tempfile::tempdir().unwrap();
        let lib = Library::open_in_memory().unwrap();
        lib.add_clip(new_clip(dir.path(), "old", 100)).unwrap();
        lib.add_clip(new_clip(dir.path(), "new", 200)).unwrap();
        let names: Vec<_> = lib
            .list_clips()
            .unwrap()
            .into_iter()
            .map(|c| c.name)
            .collect();
        assert_eq!(names, ["new", "old"]);
    }

    #[test]
    fn open_persists_to_file_and_reopens() {
        let dir = tempfile::tempdir().unwrap();
        let db = dir.path().join("library.db");
        let added = Library::open(&db)
            .unwrap()
            .add_clip(new_clip(dir.path(), "a", 1))
            .unwrap();
        let reopened = Library::open(&db).unwrap();
        assert_eq!(reopened.list_clips().unwrap(), vec![added]);
    }

    #[test]
    fn get_unknown_id_is_an_error() {
        let lib = Library::open_in_memory().unwrap();
        assert!(lib.get(42).is_err());
    }

    #[test]
    fn normalize_tag_cleans_input() {
        assert_eq!(
            normalize_tag("  #Boss  Fight "),
            Some("boss fight".to_string())
        );
        assert_eq!(normalize_tag("  "), None);
        assert_eq!(normalize_tag("#"), None);
        assert_eq!(normalize_tag(&"x".repeat(40)), Some("x".repeat(32)));
        assert_eq!(
            normalize_tag(&format!("{} y", "x".repeat(31))),
            Some("x".repeat(31))
        );
    }

    #[test]
    fn set_tags_normalizes_dedupes_and_sorts() {
        let dir = tempfile::tempdir().unwrap();
        let lib = Library::open_in_memory().unwrap();
        let id = lib.add_clip(new_clip(dir.path(), "a", 1)).unwrap().id;
        let clip = lib
            .set_tags(id, &tags(&["funny", "Boss", "boss ", " "]))
            .unwrap();
        assert_eq!(clip.tags, ["boss", "funny"]);
        assert_eq!(lib.get(id).unwrap().tags, ["boss", "funny"]);
        assert_eq!(lib.list_tags().unwrap(), ["boss", "funny"]);
    }

    #[test]
    fn tag_removed_from_its_last_clip_disappears() {
        let dir = tempfile::tempdir().unwrap();
        let lib = Library::open_in_memory().unwrap();
        let a = lib.add_clip(new_clip(dir.path(), "a", 1)).unwrap().id;
        let b = lib.add_clip(new_clip(dir.path(), "b", 2)).unwrap().id;
        lib.set_tags(a, &tags(&["boss", "funny"])).unwrap();
        lib.set_tags(b, &tags(&["boss"])).unwrap();
        lib.set_tags(a, &tags(&["boss"])).unwrap();
        assert_eq!(lib.list_tags().unwrap(), ["boss"]);
        lib.set_tags(a, &[]).unwrap();
        lib.set_tags(b, &[]).unwrap();
        assert!(lib.list_tags().unwrap().is_empty());
    }

    #[test]
    fn rename_sanitizes_and_moves_file() {
        let dir = tempfile::tempdir().unwrap();
        let lib = Library::open_in_memory().unwrap();
        let added = lib.add_clip(new_clip(dir.path(), "a", 1)).unwrap();
        let clip = lib.rename_clip(added.id, "Best: run?").unwrap();
        let expected = dir.path().join("Hades").join("Best run.mp4");
        assert_eq!(clip.name, "Best run");
        assert_eq!(clip.path, expected);
        assert!(expected.exists());
        assert!(!added.path.exists());
        assert_eq!(lib.get(added.id).unwrap(), clip);
    }

    #[test]
    fn rename_to_only_forbidden_characters_names_the_clip_clip() {
        let dir = tempfile::tempdir().unwrap();
        let lib = Library::open_in_memory().unwrap();
        let added = lib.add_clip(new_clip(dir.path(), "a", 1)).unwrap();
        let clip = lib.rename_clip(added.id, "***").unwrap();
        assert_eq!(clip.name, "Clip");
        assert_eq!(clip.path, added.path.parent().unwrap().join("Clip.mp4"));
    }

    #[test]
    fn rename_to_existing_name_gets_a_number() {
        let dir = tempfile::tempdir().unwrap();
        let lib = Library::open_in_memory().unwrap();
        lib.add_clip(new_clip(dir.path(), "Best run", 1)).unwrap();
        let other = lib.add_clip(new_clip(dir.path(), "b", 2)).unwrap();
        let clip = lib.rename_clip(other.id, "Best run").unwrap();
        assert_eq!(clip.name, "Best run (2)");
        assert_eq!(clip.path, dir.path().join("Hades").join("Best run (2).mp4"));
        assert!(clip.path.exists());
    }

    #[test]
    fn rename_to_its_own_name_keeps_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let lib = Library::open_in_memory().unwrap();
        let added = lib.add_clip(new_clip(dir.path(), "Best run", 1)).unwrap();
        let clip = lib.rename_clip(added.id, "Best run").unwrap();
        assert_eq!(clip, added);
        assert!(added.path.exists());
    }

    #[test]
    fn rename_when_file_missing_fails_and_leaves_row() {
        let dir = tempfile::tempdir().unwrap();
        let lib = Library::open_in_memory().unwrap();
        let added = lib.add_clip(new_clip(dir.path(), "a", 1)).unwrap();
        fs::remove_file(&added.path).unwrap();
        assert!(lib.rename_clip(added.id, "Best run").is_err());
        assert_eq!(lib.get(added.id).unwrap(), added);
    }

    #[test]
    fn delete_removes_row_tags_tracks_file_and_thumbnail() {
        let dir = tempfile::tempdir().unwrap();
        let lib = Library::open_in_memory().unwrap();
        let thumb = dir.path().join("thumb.jpg");
        fs::write(&thumb, b"jpg").unwrap();
        let mut c = new_clip(dir.path(), "a", 1);
        c.thumbnail_path = Some(thumb.clone());
        c.tracks = vec![track(1, "Game"), track(2, "Microphone")];
        let added = lib.add_clip(c).unwrap();
        lib.set_tags(added.id, &tags(&["boss"])).unwrap();

        lib.delete_clip_with(added.id, remove_test_file).unwrap();

        assert!(lib.get(added.id).is_err());
        assert!(lib.list_clips().unwrap().is_empty());
        assert!(lib.list_tags().unwrap().is_empty());
        assert!(lib.list_games().unwrap().is_empty());
        assert!(!added.path.exists());
        assert!(!thumb.exists());
        let conn = lib.conn();
        let count = |table: &str| -> i64 {
            conn.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0))
                .unwrap()
        };
        assert_eq!(count("clip_tags"), 0);
        assert_eq!(count("clip_tracks"), 0);
    }

    #[test]
    fn delete_keeps_row_when_file_removal_fails() {
        let dir = tempfile::tempdir().unwrap();
        let lib = Library::open_in_memory().unwrap();
        let added = lib.add_clip(new_clip(dir.path(), "a", 1)).unwrap();
        let result = lib.delete_clip_with(added.id, |_| {
            Err(AppError::Io(std::io::Error::other("locked")))
        });
        assert!(result.is_err());
        assert_eq!(lib.get(added.id).unwrap(), added);
    }

    #[test]
    fn delete_of_already_missing_file_still_removes_row() {
        let dir = tempfile::tempdir().unwrap();
        let lib = Library::open_in_memory().unwrap();
        let added = lib.add_clip(new_clip(dir.path(), "a", 1)).unwrap();
        fs::remove_file(&added.path).unwrap();
        lib.delete_clip_with(added.id, |_| panic!("no file to remove"))
            .unwrap();
        assert!(lib.list_clips().unwrap().is_empty());
    }

    #[test]
    fn delete_changes_nothing_when_file_existence_is_unknown() {
        let dir = tempfile::tempdir().unwrap();
        let lib = Library::open_in_memory().unwrap();
        let thumb = dir.path().join("thumb.jpg");
        fs::write(&thumb, b"jpg").unwrap();
        let mut c = new_clip(dir.path(), "a", 1);
        // A NUL makes the existence check itself fail, standing in for an I/O error.
        c.path = dir.path().join("Hades").join("bad\0name.mp4");
        c.thumbnail_path = Some(thumb.clone());
        let added = lib.add_clip(c).unwrap();
        let result = lib.delete_clip_with(added.id, |_| panic!("must not remove"));
        assert!(matches!(result, Err(AppError::Io(_))));
        assert_eq!(lib.get(added.id).unwrap(), added);
        assert!(thumb.exists());
    }

    #[test]
    fn tracks_come_back_in_index_order() {
        let dir = tempfile::tempdir().unwrap();
        let lib = Library::open_in_memory().unwrap();
        let mut c = new_clip(dir.path(), "a", 1);
        c.tracks = vec![track(2, "Microphone"), track(1, "Game")];
        let added = lib.add_clip(c).unwrap();
        let expected = vec![track(1, "Game"), track(2, "Microphone")];
        assert_eq!(added.tracks, expected);
        assert_eq!(lib.get(added.id).unwrap().tracks, expected);
    }

    fn clip_with_two_tracks(lib: &Library, dir: &Path) -> Clip {
        let mut c = new_clip(dir, "a", 1);
        c.tracks = vec![track(1, "Game"), track(2, "Microphone")];
        lib.add_clip(c).unwrap()
    }

    #[test]
    fn set_mix_records_the_rewritten_files_size() {
        // The UI versions the clip's media URLs with its size and length: a remixed file
        // must not keep the size of the bytes it replaced.
        let dir = tempfile::tempdir().unwrap();
        let lib = Library::open_in_memory().unwrap();
        let added = clip_with_two_tracks(&lib, dir.path());
        assert_eq!(added.size_bytes, 5);
        let clip = lib
            .set_mix(added.id, &[1], |path, _, _| {
                fs::write(path, b"remixed video")?;
                Ok(None)
            })
            .unwrap();
        assert_eq!(clip.size_bytes, 13);
        assert_eq!(lib.get(added.id).unwrap().size_bytes, 13);
    }

    #[test]
    fn set_mix_calls_remix_then_updates_tracks() {
        let dir = tempfile::tempdir().unwrap();
        let lib = Library::open_in_memory().unwrap();
        let added = clip_with_two_tracks(&lib, dir.path());
        let calls = RefCell::new(vec![]);
        let clip = lib
            .set_mix(added.id, &[1], |path, labels, indices| {
                calls
                    .borrow_mut()
                    .push((path.to_path_buf(), labels.to_vec(), indices.to_vec()));
                Ok(None)
            })
            .unwrap();
        assert_eq!(
            calls.into_inner(),
            vec![(added.path.clone(), tags(&["Game", "Microphone"]), vec![1])]
        );
        assert!(clip.tracks[0].in_mix);
        assert!(!clip.tracks[1].in_mix);
        assert_eq!(lib.get(added.id).unwrap(), clip);
    }

    #[test]
    fn set_mix_with_unknown_index_is_invalid_input() {
        let dir = tempfile::tempdir().unwrap();
        let lib = Library::open_in_memory().unwrap();
        let added = clip_with_two_tracks(&lib, dir.path());
        let called = RefCell::new(false);
        let result = lib.set_mix(added.id, &[9], |_, _, _| {
            *called.borrow_mut() = true;
            Ok(None)
        });
        assert!(matches!(result, Err(AppError::InvalidInput(_))));
        assert!(!called.into_inner());
        assert_eq!(lib.get(added.id).unwrap(), added);
    }

    #[test]
    fn set_mix_leaves_rows_when_remix_fails() {
        let dir = tempfile::tempdir().unwrap();
        let lib = Library::open_in_memory().unwrap();
        let added = clip_with_two_tracks(&lib, dir.path());
        let result = lib.set_mix(added.id, &[1], |_, _, _| {
            Err(AppError::Ffmpeg("boom".into()))
        });
        assert!(matches!(result, Err(AppError::Ffmpeg(_))));
        assert_eq!(lib.get(added.id).unwrap(), added);
    }

    #[test]
    fn set_mix_with_no_tracks_is_allowed() {
        let dir = tempfile::tempdir().unwrap();
        let lib = Library::open_in_memory().unwrap();
        let added = clip_with_two_tracks(&lib, dir.path());
        let clip = lib.set_mix(added.id, &[], |_, _, _| Ok(None)).unwrap();
        assert!(clip.tracks.iter().all(|t| !t.in_mix));
    }

    #[test]
    fn add_clip_with_tags_stores_both_in_one_go() {
        let dir = tempfile::tempdir().unwrap();
        let lib = Library::open_in_memory().unwrap();
        let mut c = new_clip(dir.path(), "edit", 5);
        c.tracks = vec![track(1, "Game")];
        let clip = lib
            .add_clip_with_tags(c, &tags(&["Boss", "funny", "boss"]))
            .unwrap();
        assert_eq!(clip.tags, ["boss", "funny"]);
        assert_eq!(clip.tracks, vec![track(1, "Game")]);
        assert_eq!(lib.get(clip.id).unwrap(), clip);
        assert_eq!(lib.list_tags().unwrap(), ["boss", "funny"]);
    }

    #[test]
    fn add_clip_with_tags_adds_nothing_when_the_path_is_taken() {
        let dir = tempfile::tempdir().unwrap();
        let lib = Library::open_in_memory().unwrap();
        let first = lib.add_clip(new_clip(dir.path(), "a", 1)).unwrap();
        let again = new_clip(dir.path(), "a", 2);
        assert!(lib.add_clip_with_tags(again, &tags(&["x"])).is_err());
        assert_eq!(lib.list_clips().unwrap(), vec![first]);
        assert!(lib.list_tags().unwrap().is_empty());
    }

    #[test]
    fn replace_file_keeps_id_tags_and_created_at_and_swaps_the_rest() {
        let dir = tempfile::tempdir().unwrap();
        let lib = Library::open_in_memory().unwrap();
        let old_thumb = dir.path().join("old.jpg");
        fs::write(&old_thumb, b"jpg").unwrap();
        let mut c = new_clip(dir.path(), "a", 7);
        c.thumbnail_path = Some(old_thumb.clone());
        c.tracks = vec![track(1, "Game"), track(2, "Microphone")];
        let added = lib.add_clip(c).unwrap();
        lib.set_tags(added.id, &tags(&["boss"])).unwrap();

        let new_thumb = dir.path().join("new.jpg");
        fs::write(&new_thumb, b"jpg").unwrap();
        let new_path = dir.path().join("Ember Run").join("Edited.mp4");
        let clip = lib
            .replace_clip_file(
                added.id,
                ReplacedFile {
                    path: new_path.clone(),
                    name: "Edited".into(),
                    duration_ms: 12_345,
                    size_bytes: 99,
                    thumbnail_path: Some(new_thumb.clone()),
                    tracks: vec![ClipTrack {
                        index: 1,
                        label: "Microphone".into(),
                        in_mix: true,
                    }],
                    loudness: None,
                },
            )
            .unwrap();
        assert_eq!(clip.id, added.id);
        assert_eq!(clip.path, new_path);
        assert_eq!(clip.name, "Edited");
        assert_eq!(clip.created_at, 7);
        assert_eq!(clip.game_id, added.game_id);
        assert_eq!(clip.duration_ms, 12_345);
        assert_eq!(clip.size_bytes, 99);
        assert_eq!(clip.thumbnail_path, Some(new_thumb.clone()));
        assert_eq!(clip.tags, ["boss"]);
        assert_eq!(clip.tracks.len(), 1);
        assert_eq!(clip.tracks[0].label, "Microphone");
        assert_eq!(lib.get(added.id).unwrap(), clip);
        assert!(!old_thumb.exists(), "the old thumbnail is removed");
        assert!(new_thumb.exists());
    }

    #[test]
    fn take_over_moves_the_file_to_the_kept_clip_and_removes_the_other() {
        let dir = tempfile::tempdir().unwrap();
        let lib = Library::open_in_memory().unwrap();
        let old_thumb = dir.path().join("old.jpg");
        fs::write(&old_thumb, b"jpg").unwrap();
        let mut c = new_clip(dir.path(), "a", 7);
        c.thumbnail_path = Some(old_thumb.clone());
        c.tracks = vec![track(1, "Game"), track(2, "Microphone")];
        let keep = lib.add_clip(c).unwrap();
        lib.set_tags(keep.id, &tags(&["boss"])).unwrap();
        let new_thumb = dir.path().join("new.jpg");
        fs::write(&new_thumb, b"jpg").unwrap();
        let mut e = new_clip(dir.path(), "a (2)", 9);
        e.thumbnail_path = Some(new_thumb.clone());
        e.duration_ms = 4_000;
        e.tracks = vec![track(1, "Microphone")];
        let edit = lib.add_clip_with_tags(e, &tags(&["boss", "copy"])).unwrap();

        let clip = lib.take_over(keep.id, edit.id).unwrap();
        assert_eq!(clip.id, keep.id);
        assert_eq!((clip.path.clone(), clip.name.clone()), (edit.path.clone(), edit.name.clone()));
        assert_eq!(clip.created_at, 7);
        assert_eq!(clip.duration_ms, 4_000);
        assert_eq!(clip.thumbnail_path, Some(new_thumb.clone()));
        assert_eq!(clip.tags, ["boss"]);
        assert_eq!(clip.tracks.len(), 1);
        assert!(lib.get(edit.id).is_err());
        assert_eq!(lib.list_clips().unwrap(), vec![clip]);
        assert!(!old_thumb.exists() && new_thumb.exists());
        assert!(lib.take_over(keep.id, edit.id).is_err(), "the other clip is gone");
    }

    #[test]
    fn replace_file_of_an_unknown_clip_is_invalid_input() {
        let lib = Library::open_in_memory().unwrap();
        let result = lib.replace_clip_file(
            9,
            ReplacedFile {
                path: PathBuf::from(r"C:\x.mp4"),
                name: "x".into(),
                duration_ms: 1,
                size_bytes: 1,
                thumbnail_path: None,
                tracks: vec![],
                loudness: None,
            },
        );
        assert!(matches!(result, Err(AppError::InvalidInput(_))));
    }

    #[test]
    fn list_games_counts_clips_by_game_name() {
        let dir = tempfile::tempdir().unwrap();
        let lib = Library::open_in_memory().unwrap();
        lib.add_clip(new_clip(dir.path(), "a", 1)).unwrap();
        lib.add_clip(new_clip(dir.path(), "b", 2)).unwrap();
        let mut ori = new_clip(dir.path(), "c", 3);
        ori.game_id = "steam:1057090".into();
        ori.game_name = "Ori and the Will of the Wisps".into();
        lib.add_clip(ori).unwrap();
        let mut aaa = new_clip(dir.path(), "d", 4);
        aaa.game_id = "epic:aaa".into();
        aaa.game_name = "Alan Wake 2".into();
        let aaa_id = lib.add_clip(aaa).unwrap().id;
        lib.delete_clip_with(aaa_id, remove_test_file).unwrap();

        let games = lib.list_games().unwrap();
        assert_eq!(
            games,
            vec![
                GameCount {
                    game_id: "steam:1145360".into(),
                    game_name: "Hades".into(),
                    clips: 2,
                    screenshots: 0,
                },
                GameCount {
                    game_id: "steam:1057090".into(),
                    game_name: "Ori and the Will of the Wisps".into(),
                    clips: 1,
                    screenshots: 0,
                },
            ]
        );
    }
}
