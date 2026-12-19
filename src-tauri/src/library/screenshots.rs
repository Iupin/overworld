//! Screenshots as library items (schema 5): the PNGs in `<clips folder>\<game folder>\Screenshots`.
//!
//! They have a table of their own, so nothing that works on clips (normalisation, FFmpeg
//! thumbnails and probes, trims, the Editor, imports, tracks, tags) ever sees one. A row is
//! added when the screenshot hotkey saves one, and by the rescan for a PNG that has none
//! (screenshots saved before they were library items, or put there by hand); the rescan drops
//! rows whose file is gone. A clips-folder move repoints them like clips (see
//! [`Library::repoint_file`]). Each gets a small JPEG thumbnail made after its row exists (see
//! `backfill::fill_screenshot_thumbnails`).

use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

use rusqlite::{params, Connection, OptionalExtension, Row};

use super::db::{path_text, rename_target, Library};
use super::names::SCREENSHOT_FALLBACK_NAME;
use super::delete_many::skip_detail;
use super::order::upsert_game;
use super::rescan::{game_id_for_folder, is_gone, path_key};
use crate::error::{AppError, Result};
use crate::types::{DeleteSkipReason, Screenshot, ScreenshotDeleteOutcome};

/// The folder in each game folder that holds its screenshots (as `screenshot::FOLDER`).
const FOLDER: &str = "Screenshots";

const SELECT_SHOT: &str = "SELECT s.id, s.path, s.game_id, g.name, s.name, s.created_at, s.size_bytes, \
     s.width, s.height, s.thumbnail_path, s.favourite \
     FROM screenshots s JOIN games g ON g.id = s.game_id";

/// A screenshot to be added to the library.
#[derive(Debug, Clone, PartialEq)]
pub struct NewScreenshot {
    pub path: PathBuf,
    pub game_id: String,
    pub game_name: String,
    /// Unix seconds.
    pub created_at: i64,
    pub size_bytes: i64,
    pub width: u32,
    pub height: u32,
}

impl Library {
    /// Adds a screenshot (and its game, or renames it). If a row has its path already (a
    /// rescan found the file first, maybe while it was still being written) that row is
    /// returned with `s`'s game, time, size and dimensions (the saved values are the true
    /// ones); its name, favourite and thumbnail stay.
    pub fn add_screenshot(&self, s: NewScreenshot) -> Result<Screenshot> {
        let mut conn = self.conn();
        let tx = conn.transaction()?;
        upsert_game(&tx, &s.game_id, &s.game_name)?;
        let name = s
            .path
            .file_stem()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        tx.execute(
            "INSERT INTO screenshots (path, game_id, name, created_at, size_bytes, width, height) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7) \
             ON CONFLICT(path) DO UPDATE SET game_id = excluded.game_id, created_at = excluded.created_at, \
             size_bytes = excluded.size_bytes, width = excluded.width, height = excluded.height",
            params![path_text(&s.path), s.game_id, name, s.created_at, s.size_bytes, s.width, s.height],
        )?;
        let id: i64 = tx.query_row("SELECT id FROM screenshots WHERE path = ?1", [path_text(&s.path)], |r| r.get(0))?;
        tx.commit()?;
        get_screenshot(&conn, id)
    }

    /// The screenshot with `id`; `InvalidInput` if there is none.
    pub fn get_screenshot(&self, id: i64) -> Result<Screenshot> {
        get_screenshot(&self.conn(), id)
    }

    /// All screenshots, newest first.
    pub fn list_screenshots(&self) -> Result<Vec<Screenshot>> {
        self.select_screenshots("ORDER BY s.created_at DESC, s.id DESC")
    }

    /// Screenshots without a thumbnail, newest first.
    pub fn screenshots_missing_thumbnail(&self) -> Result<Vec<Screenshot>> {
        self.select_screenshots("WHERE s.thumbnail_path IS NULL ORDER BY s.created_at DESC, s.id DESC")
    }

    fn select_screenshots(&self, rest: &str) -> Result<Vec<Screenshot>> {
        let conn = self.conn();
        let mut stmt = conn.prepare(&format!("{SELECT_SHOT} {rest}"))?;
        let shots = stmt
            .query_map([], shot_from_row)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(shots)
    }

    /// Gives screenshot `id` the thumbnail `jpg`, made from its file at `made_from`, if it has
    /// none and its file is still there; whether it took it (not: it is gone, was renamed or
    /// moved meanwhile, or has one already; the caller then deletes `jpg`).
    pub fn set_screenshot_thumbnail(&self, id: i64, made_from: &Path, jpg: &Path) -> Result<bool> {
        let changed = self.conn().execute(
            "UPDATE screenshots SET thumbnail_path = ?1 WHERE id = ?2 AND path = ?3 AND thumbnail_path IS NULL",
            params![path_text(jpg), id, path_text(made_from)],
        )?;
        Ok(changed > 0)
    }

    /// The id of the screenshot stored at `path` (compared case-insensitively), if any.
    pub fn screenshot_at(&self, path: &Path) -> Result<Option<i64>> {
        super::db::row_id_at(&self.conn(), "screenshots", path)
    }

    /// Renames the screenshot's file to the sanitized `new_name` (numbered if taken), then
    /// its row, exactly as [`Library::rename_clip`] does. Its thumbnail stays (it is not named
    /// after the file).
    pub fn rename_screenshot(&self, id: i64, new_name: &str) -> Result<Screenshot> {
        let conn = self.conn();
        let shot = get_screenshot(&conn, id)?;
        let (target, name) = rename_target(&shot.path, new_name, "png", SCREENSHOT_FALLBACK_NAME)?;
        let moved = target != shot.path;
        if moved {
            fs::rename(&shot.path, &target)?;
        }
        let updated = conn.execute(
            "UPDATE screenshots SET path = ?1, name = ?2 WHERE id = ?3",
            params![path_text(&target), name, id],
        );
        if let Err(e) = updated {
            if moved {
                // Best effort: put the file back so it still matches the row.
                let _ = fs::rename(&target, &shot.path);
            }
            return Err(e.into());
        }
        get_screenshot(&conn, id)
    }

    /// Makes screenshot `id` a favourite or no longer one; nothing else changes.
    pub fn set_screenshot_favourite(&self, id: i64, favourite: bool) -> Result<Screenshot> {
        let conn = self.conn();
        let changed = conn.execute("UPDATE screenshots SET favourite = ?1 WHERE id = ?2", params![favourite, id])?;
        if changed == 0 {
            return Err(no_screenshot(id));
        }
        get_screenshot(&conn, id)
    }

    /// Deletes screenshot `id`: its file through `remove_file` (the Recycle Bin in the app)
    /// if it still exists, then its row, then its thumbnail. Nothing changes if the file's
    /// existence cannot be determined or `remove_file` fails. A file already gone is no
    /// error: the row goes.
    pub fn delete_screenshot_with(&self, id: i64, remove_file: impl FnOnce(&Path) -> Result<()>) -> Result<()> {
        let shot = self.get_screenshot(id)?;
        if shot.path.try_exists()? {
            remove_file(&shot.path)?;
        }
        // The thumbnail as the row has it when it goes (one may have been added meanwhile).
        let thumbnail: Option<Option<String>> = self
            .conn()
            .query_row("DELETE FROM screenshots WHERE id = ?1 RETURNING thumbnail_path", [id], |r| r.get(0))
            .optional()?;
        if let Some(Some(thumbnail)) = thumbnail {
            // The screenshot is gone; a thumbnail that cannot be deleted is only litter.
            let _ = fs::remove_file(thumbnail);
        }
        Ok(())
    }

    /// Deletes the screenshots `ids` (each once, in the given order), with an outcome each,
    /// as [`Library::delete_clips_by`] does for clips: one no longer in
    /// the library is `NotFound`, one `refuse` gives a reason for is skipped with it, one
    /// `delete` fails for is `NotRemoved`. Never stops early.
    pub fn delete_screenshots_by(
        &self,
        ids: &[i64],
        mut refuse: impl FnMut(&Screenshot) -> Option<DeleteSkipReason>,
        mut delete: impl FnMut(i64) -> Result<()>,
    ) -> Vec<ScreenshotDeleteOutcome> {
        let mut seen = HashSet::new();
        ids.iter()
            .filter(|id| seen.insert(**id))
            .map(|&id| {
                let outcome = |deleted, reason, detail| ScreenshotDeleteOutcome {
                    screenshot_id: id,
                    deleted,
                    reason,
                    detail,
                };
                let shot = match self.get_screenshot(id) {
                    Ok(shot) => shot,
                    Err(AppError::InvalidInput(_)) => return outcome(false, Some(DeleteSkipReason::NotFound), None),
                    Err(e) => return outcome(false, Some(DeleteSkipReason::NotRemoved), Some(e.message())),
                };
                if let Some(reason) = refuse(&shot) {
                    return outcome(false, Some(reason), None);
                }
                match delete(id) {
                    Ok(()) => outcome(true, None, None),
                    Err(e) => outcome(false, Some(DeleteSkipReason::NotRemoved), Some(skip_detail(&e))),
                }
            })
            .collect()
    }

    /// The screenshot part of a rescan: rows of screenshots under `clips_dir` whose file is
    /// confirmed gone are removed (with their thumbnails), and PNGs directly in a
    /// `<game folder>\Screenshots` folder that have no row are added. Only new files are read
    /// (their size, time and PNG header); known ones cost nothing but the folder listing.
    /// Fails, changing nothing, if `clips_dir` cannot be read.
    pub(super) fn rescan_screenshots(&self, clips_dir: &Path) -> Result<bool> {
        let on_disk = screenshot_files(clips_dir)?;
        let known: Vec<(i64, PathBuf, i64)> = {
            let conn = self.conn();
            let mut stmt = conn.prepare("SELECT id, path, size_bytes FROM screenshots")?;
            let rows = stmt
                .query_map([], |r| Ok((r.get(0)?, PathBuf::from(r.get::<_, String>(1)?), r.get(2)?)))?
                .collect::<rusqlite::Result<_>>()?;
            rows
        };
        // File checks happen without the lock held.
        let listed: HashMap<String, u64> = on_disk.iter().map(|f| (path_key(&f.path), f.len)).collect();
        let listed_keys: HashSet<String> = listed.keys().cloned().collect();
        let (gone, present): (Vec<_>, Vec<_>) =
            known.into_iter().partition(|(_, p, _)| is_gone(p, clips_dir, &listed_keys));
        // A row whose file's size is not the size it has (caught by a rescan while the hotkey
        // was still writing it, and the save could not add its own values; or replaced by
        // hand): its size and dimensions are read again and its thumbnail is made again. The size comes from the folder listing, so known files
        // are not opened otherwise.
        let resized: Vec<(i64, PathBuf, i64, u32, u32)> = present
            .iter()
            .filter_map(|(id, path, size)| {
                let len = *listed.get(&path_key(path))?;
                let len = i64::try_from(len).unwrap_or(i64::MAX);
                (len != *size).then(|| {
                    let (w, h) = png_size(path).unwrap_or((0, 0));
                    (*id, path.clone(), len, w, h)
                })
            })
            .collect();
        let present: HashSet<String> = present.iter().map(|(_, p, _)| path_key(p)).collect();
        let new_files: Vec<FoundShot> = on_disk
            .into_iter()
            .filter(|f| !present.contains(&path_key(&f.path)))
            .filter_map(|f| FoundShot::describe(f.path, f.folder))
            .collect();
        if gone.is_empty() && new_files.is_empty() && resized.is_empty() {
            return Ok(false);
        }
        let mut thumbnails = Vec::new();
        let mut changed = false;
        {
            let mut conn = self.conn();
            let tx = conn.transaction()?;
            for (id, path, len, width, height) in &resized {
                // Its picture changed too: the thumbnail is made again.
                let old: Option<Option<String>> = tx
                    .query_row(
                        "SELECT thumbnail_path FROM screenshots WHERE id = ?1 AND path = ?2",
                        params![id, path_text(path)],
                        |r| r.get(0),
                    )
                    .optional()?;
                let Some(old) = old else { continue };
                tx.execute(
                    "UPDATE screenshots SET size_bytes = ?1, width = ?2, height = ?3, thumbnail_path = NULL WHERE id = ?4",
                    params![len, width, height, id],
                )?;
                thumbnails.extend(old);
                changed = true;
            }
            for (id, path, _) in &gone {
                // The row may have been renamed or repointed since the listing.
                let dropped: Option<Option<String>> = tx
                    .query_row(
                        "DELETE FROM screenshots WHERE id = ?1 AND path = ?2 RETURNING thumbnail_path",
                        params![id, path_text(path)],
                        |r| r.get(0),
                    )
                    .optional()?;
                if let Some(thumbnail) = dropped {
                    changed = true;
                    thumbnails.extend(thumbnail);
                }
            }
            for found in new_files {
                let game_id = game_id_for_folder(&tx, &found.folder)?;
                let game_name: String = tx
                    .query_row("SELECT name FROM games WHERE id = ?1", [&game_id], |r| r.get(0))
                    .optional()?
                    .unwrap_or_else(|| found.folder.clone());
                upsert_game(&tx, &game_id, &game_name)?;
                // Saved by the hotkey since the listing: that row stays as it is.
                changed |= tx.execute(
                    "INSERT INTO screenshots (path, game_id, name, created_at, size_bytes, width, height) \
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7) ON CONFLICT(path) DO NOTHING",
                    params![
                        path_text(&found.path),
                        game_id,
                        found.name,
                        found.created_at,
                        found.size_bytes,
                        found.width,
                        found.height
                    ],
                )? > 0;
            }
            tx.commit()?;
        }
        for thumbnail in thumbnails {
            let _ = fs::remove_file(thumbnail);
        }
        Ok(changed)
    }
}

/// Rewrites screenshot and thumbnail paths in `moved` (old path to new, `None`: unchanged),
/// for [`Library::repoint`].
pub(super) fn repoint_screenshots(tx: &Connection, moved: impl Fn(&Path) -> Option<PathBuf>) -> Result<()> {
    let rows: Vec<(i64, PathBuf, Option<PathBuf>)> = {
        let mut stmt = tx.prepare("SELECT id, path, thumbnail_path FROM screenshots")?;
        let rows = stmt
            .query_map([], |r| {
                Ok((r.get(0)?, PathBuf::from(r.get::<_, String>(1)?), r.get::<_, Option<String>>(2)?.map(PathBuf::from)))
            })?
            .collect::<rusqlite::Result<_>>()?;
        rows
    };
    for (id, path, thumbnail) in rows {
        let new_path = moved(&path);
        let new_thumbnail = thumbnail.as_deref().and_then(&moved);
        if new_path.is_none() && new_thumbnail.is_none() {
            continue;
        }
        tx.execute(
            "UPDATE screenshots SET path = ?1, thumbnail_path = ?2 WHERE id = ?3",
            params![
                path_text(&new_path.unwrap_or(path)),
                new_thumbnail.or(thumbnail).as_deref().map(path_text),
                id
            ],
        )?;
    }
    Ok(())
}

/// The paths of all screenshot rows (for the clips-folder move's repairs).
pub(crate) fn screenshot_paths(library: &Library) -> Result<Vec<PathBuf>> {
    let conn = library.conn();
    let mut stmt = conn.prepare("SELECT path FROM screenshots")?;
    let rows = stmt
        .query_map([], |r| Ok(PathBuf::from(r.get::<_, String>(0)?)))?
        .collect::<rusqlite::Result<_>>()?;
    Ok(rows)
}

fn no_screenshot(id: i64) -> AppError {
    AppError::InvalidInput(format!("no screenshot with id {id}"))
}

fn get_screenshot(conn: &Connection, id: i64) -> Result<Screenshot> {
    conn.query_row(&format!("{SELECT_SHOT} WHERE s.id = ?1"), [id], shot_from_row)
        .optional()?
        .ok_or_else(|| no_screenshot(id))
}

fn shot_from_row(r: &Row) -> rusqlite::Result<Screenshot> {
    Ok(Screenshot {
        id: r.get(0)?,
        path: PathBuf::from(r.get::<_, String>(1)?),
        game_id: r.get(2)?,
        game_name: r.get(3)?,
        name: r.get(4)?,
        created_at: r.get(5)?,
        size_bytes: r.get(6)?,
        width: r.get(7)?,
        height: r.get(8)?,
        thumbnail_path: r.get::<_, Option<String>>(9)?.map(PathBuf::from),
        favourite: r.get(10)?,
    })
}

/// A PNG found by a rescan, with what is needed to add it.
struct FoundShot {
    path: PathBuf,
    folder: String,
    name: String,
    created_at: i64,
    size_bytes: i64,
    width: u32,
    height: u32,
}

impl FoundShot {
    /// `None` if the file vanished or cannot be read since it was listed.
    fn describe(path: PathBuf, folder: String) -> Option<FoundShot> {
        let meta = fs::metadata(&path).ok()?;
        let name = path.file_stem()?.to_string_lossy().into_owned();
        let created_at = created_at_from_name(&name).unwrap_or_else(|| {
            meta.modified()
                .map(|t| chrono::DateTime::<chrono::Utc>::from(t).timestamp())
                .unwrap_or(0)
        });
        let (width, height) = png_size(&path).unwrap_or((0, 0));
        Some(FoundShot {
            size_bytes: i64::try_from(meta.len()).unwrap_or(i64::MAX),
            created_at,
            name,
            width,
            height,
            path,
            folder,
        })
    }
}

/// A PNG in a `Screenshots` folder, as the folder listing gives it.
struct ListedShot {
    path: PathBuf,
    /// The game folder's name.
    folder: String,
    /// Its size in bytes, from the listing.
    len: u64,
}

/// Each `.png` (any case) directly inside a `Screenshots` folder of a first-level folder of
/// `clips_dir`. Game folders without one, and unreadable ones, add nothing; an unreadable
/// `clips_dir` is an error.
fn screenshot_files(clips_dir: &Path) -> Result<Vec<ListedShot>> {
    let mut found = Vec::new();
    for entry in fs::read_dir(clips_dir)? {
        let game_dir = entry?.path();
        let Some(folder) = game_dir.file_name().map(|n| n.to_string_lossy().into_owned()) else {
            continue;
        };
        let Ok(files) = fs::read_dir(game_dir.join(FOLDER)) else {
            continue;
        };
        for entry in files.flatten() {
            let path = entry.path();
            let is_png = path.extension().is_some_and(|e| e.eq_ignore_ascii_case("png"));
            // On Windows the listing carries the metadata: no file is opened for it.
            let Ok(meta) = entry.metadata() else { continue };
            if is_png && meta.is_file() {
                found.push(ListedShot { path, folder: folder.clone(), len: meta.len() });
            }
        }
    }
    Ok(found)
}

/// The local time in a screenshot's name (`<game> YYYY-MM-DD HH-mm-ss`, maybe with ` (n)`
/// after it, as the hotkey names them) as unix seconds; `None` if the name does not end so.
pub fn created_at_from_name(stem: &str) -> Option<i64> {
    let base = match stem.strip_suffix(')').and_then(|s| s.rsplit_once(" (")) {
        Some((base, n)) if !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()) => base,
        _ => stem,
    };
    const STAMP: usize = "YYYY-MM-DD HH-mm-ss".len();
    let start = base.len().checked_sub(STAMP)?;
    if !base.is_char_boundary(start) || (start > 0 && !base[..start].ends_with(' ')) {
        return None;
    }
    let local = chrono::NaiveDateTime::parse_from_str(&base[start..], "%Y-%m-%d %H-%M-%S").ok()?;
    local_to_unix(local)
}

/// A local time as unix seconds (the earlier one when the clock was set back).
pub fn local_to_unix(local: chrono::NaiveDateTime) -> Option<i64> {
    use chrono::TimeZone;
    chrono::Local.from_local_datetime(&local).earliest().map(|t| t.timestamp())
}

/// Width and height from a PNG file's header (its first 24 bytes); `None` if it is not one.
pub fn png_size(path: &Path) -> Option<(u32, u32)> {
    const SIGNATURE: &[u8; 8] = b"\x89PNG\r\n\x1a\n";
    let mut header = [0u8; 24];
    fs::File::open(path).ok()?.read_exact(&mut header).ok()?;
    if &header[..8] != SIGNATURE || &header[12..16] != b"IHDR" {
        return None;
    }
    let width = u32::from_be_bytes(header[16..20].try_into().ok()?);
    let height = u32::from_be_bytes(header[20..24].try_into().ok()?);
    Some((width, height))
}
