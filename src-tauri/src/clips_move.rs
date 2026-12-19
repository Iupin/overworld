//! Moving the game folders of the clips folder into a new clips folder, with the library
//! following every file.
//!
//! Invariant: no failure path deletes or orphans a library row whose file still exists.
//! - **One file at a time.** Each file moves on its own, and its row is repointed right
//!   after. A failed repoint is retried. If it still fails, the file is moved back
//!   (also retried).
//! - **Rollback.** Any failure undoes the whole move, newest file first. A file that cannot
//!   be moved back stays where it is, with its row pointing at it. The result is then
//!   [`MoveError::Split`].
//! - **Stuck files and stray copies.** Some failures leave a file whose row does not point
//!   at it yet:
//!   - "stuck": both the repoint and the move back kept failing, so the file sits at one
//!     path while its row names another;
//!   - "stray copy": a copied file whose source and copy could both not be deleted.
//!
//!   Each such pair goes into [`PendingRepoints`], a small file in the app data folder.
//! - **Crashes.** A "move in progress" marker (old and new folder) is written before the
//!   first file moves and removed when the switch ends. If the app dies in between, the
//!   next repair reconciles: a row whose file is missing is pointed at the same relative
//!   path in the other folder, if a file is there.
//! - **Repairs.** [`PendingRepoints::repair`] reconciles a left-over marker, then applies
//!   the pending entries. It runs at startup, before every rescan
//!   ([`rescan_with_repairs`]) and before every switch of the clips folder. While anything
//!   is left to repair, rescans and switches are refused. So a rescan neither deletes a
//!   stuck row nor inserts a stuck file or stray copy as a fresh row.
//! - **Source folders.** They are removed only once empty, bottom-up with `remove_dir`. A
//!   clip saved into a source folder during the move is never deleted.
//! - **Saves during a move.** [`MoveJournal`] records where moved files went. The save flow
//!   adds a clip under the journal lock, at the place the journal says its file is now. A
//!   file's repoint and journal entry happen under that lock too, but the file copy itself
//!   does not.
//!   - Save adds first: the move's repoint, which works by path, then carries the new row
//!     along.
//!   - Repoint first: the save finds the journal entry and adds the row at the new path.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use crate::error::{AppError, Result};
use crate::library::names::is_recorder_temp;
use crate::library::Library;
use crate::types::Settings;

/// How many times a failing repoint or move back is tried before giving up.
const TRIES: u32 = 3;
/// Pause between those tries.
const RETRY_PAUSE: Duration = Duration::from_millis(100);

/// Why moving one file failed.
#[derive(Debug)]
pub enum MoveFileError {
    /// The file is still at `from`, and only there.
    Unchanged(AppError),
    /// The file was copied to `to`, but neither the source nor the copy could be deleted.
    /// The file now exists in both places. The one at `from` counts; the copy is a stray.
    Duplicated(AppError),
}

/// The effects of moving clips, so tests can make them fail.
pub trait MoveOps {
    /// Moves one file. Never overwrites. On error, see [`MoveFileError`] for where the file is.
    fn move_file(&self, from: &Path, to: &Path) -> std::result::Result<(), MoveFileError>;
    /// Points the library row (clip or screenshot) of the file at `from` (if any) at `to`.
    fn repoint(&self, from: &Path, to: &Path) -> Result<()>;
    /// The paths of all library rows (clips and screenshots).
    fn rows(&self) -> Result<Vec<PathBuf>>;
}

/// The real [`MoveOps`]: the file system and the library.
pub struct LibraryMoves<'a>(pub &'a Library);

impl MoveOps for LibraryMoves<'_> {
    fn move_file(&self, from: &Path, to: &Path) -> std::result::Result<(), MoveFileError> {
        move_file(from, to)
    }

    fn repoint(&self, from: &Path, to: &Path) -> Result<()> {
        self.0.repoint_file(from, to)
    }

    /// Clips' and screenshots' paths.
    fn rows(&self) -> Result<Vec<PathBuf>> {
        let mut rows: Vec<PathBuf> = self.0.list_clips()?.into_iter().map(|c| c.path).collect();
        rows.extend(crate::library::screenshots::screenshot_paths(self.0)?);
        Ok(rows)
    }
}

// ---- save redirection ----

/// Where files moved by recent moves went, so a save that was running during a move can
/// add its clip where the file is now.
///
/// Only saves already running when a move listed its files can need an entry: a file
/// written after the listing is never moved. So [`MoveJournal::clear`] waits until no
/// tracked save is running.
#[derive(Default)]
pub struct MoveJournal(Mutex<Journal>);

#[derive(Default)]
struct Journal {
    /// Lowercased former path -> new path.
    moved: HashMap<String, PathBuf>,
    /// Saves running now (see [`MoveJournal::track_save`]).
    saves: usize,
    /// A clear was asked for while saves were running.
    clear_when_idle: bool,
}

/// Keeps a save counted as running until dropped.
pub struct SaveTracking<'a>(&'a MoveJournal);

impl Drop for SaveTracking<'_> {
    fn drop(&mut self) {
        let mut journal = self.0.lock();
        journal.saves = journal.saves.saturating_sub(1);
        if journal.saves == 0 && journal.clear_when_idle {
            journal.moved.clear();
            journal.clear_when_idle = false;
        }
    }
}

impl MoveJournal {
    /// Forgets moved files: at once if no save is running, else when the last one ends.
    pub fn clear(&self) {
        let mut journal = self.lock();
        if journal.saves == 0 {
            journal.moved.clear();
            journal.clear_when_idle = false;
        } else {
            journal.clear_when_idle = true;
        }
    }

    /// Counts a save as running until the returned guard is dropped. Take it before the
    /// clip file is written.
    pub fn track_save(&self) -> SaveTracking<'_> {
        self.lock().saves += 1;
        SaveTracking(self)
    }

    /// Runs `f` with the place where the file saved at `path` is now, following a file
    /// moved more than once. No repoint runs while `f` runs. If `f` adds a row at the old
    /// path, a later repoint of the file moves that row too, so the row always ends up
    /// pointing at the file.
    pub fn with_current_path<T>(&self, path: &Path, f: impl FnOnce(&Path) -> T) -> T {
        let journal = self.lock();
        let mut current = path.to_path_buf();
        // Bounded, in case of a cycle (moves only go forward and back, so none is expected).
        for _ in 0..16 {
            match journal.moved.get(&key(&current)) {
                Some(next) => current = next.clone(),
                None => break,
            }
        }
        f(&current)
    }

    fn lock(&self) -> MutexGuard<'_, Journal> {
        self.0.lock().unwrap_or_else(|p| p.into_inner())
    }
}

// ---- repairs ----

/// A file whose library row does not point at it yet.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PendingRepoint {
    /// Where the file is.
    pub file: PathBuf,
    /// The path its row names.
    pub row: PathBuf,
    /// `file` is a stray copy of the file at `row`, which counts: while `row` exists, the
    /// repair deletes the copy instead of repointing.
    #[serde(default)]
    pub stray_copy: bool,
}

/// The "move in progress" marker.
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct MoveMarker {
    old_dir: PathBuf,
    new_dir: PathBuf,
}

/// What failed moves left to repair, kept in files in the app data folder so the repairs
/// survive a restart or a crash:
/// - the pending entries (stuck files and stray copies);
/// - the "move in progress" marker.
///
/// Both files are written atomically. A missing file means nothing to repair. A file that
/// cannot be parsed is renamed aside (`<name>.bad-<unix seconds>`) and counts as empty. A
/// file that cannot be read is an error, so the repair is postponed.
pub struct PendingRepoints {
    file: PathBuf,
    marker: PathBuf,
    lock: Mutex<()>,
}

impl PendingRepoints {
    pub fn new(file: PathBuf, marker: PathBuf) -> Self {
        PendingRepoints {
            file,
            marker,
            lock: Mutex::new(()),
        }
    }

    /// Adds an entry.
    pub fn add(&self, entry: PendingRepoint) -> Result<()> {
        let _guard = self.guard();
        let mut entries = self.load()?;
        entries.push(entry);
        self.store(&entries)
    }

    /// The entries.
    pub fn entries(&self) -> Result<Vec<PendingRepoint>> {
        let _guard = self.guard();
        self.load()
    }

    /// Drops the entries whose row is `row`.
    pub fn remove_for_row(&self, row: &Path) -> Result<()> {
        let _guard = self.guard();
        let entries = self.load()?;
        let keep: Vec<_> = entries
            .iter()
            .filter(|e| !same_path(&e.row, row))
            .cloned()
            .collect();
        if keep != entries {
            self.store(&keep)?;
        }
        Ok(())
    }

    /// Writes the marker; call before the first file of a move moves.
    pub fn begin_move(&self, old_dir: &Path, new_dir: &Path) -> Result<()> {
        let _guard = self.guard();
        let marker = MoveMarker {
            old_dir: old_dir.to_path_buf(),
            new_dir: new_dir.to_path_buf(),
        };
        write_atomic(&self.marker, &to_json(&marker)?)
    }

    /// Removes the marker, trying twice; call when the switch has ended. A failure is
    /// logged and returned. A marker left behind is removed by the next repair, which
    /// reconciles only if it still names the current clips folder.
    pub fn end_move(&self) -> Result<()> {
        let _guard = self.guard();
        let removed = remove_if_exists(&self.marker).or_else(|_| {
            std::thread::sleep(RETRY_PAUSE);
            remove_if_exists(&self.marker)
        });
        if let Err(e) = &removed {
            crate::applog::warn(&format!(
                "cannot remove {} (tried twice): {e}",
                self.marker.display()
            ));
        }
        removed
    }

    /// Whether a move is marked as in progress.
    pub fn move_marked(&self) -> bool {
        self.marker.exists()
    }

    /// Reconciles after a crashed move (if the marker is there), then applies the pending
    /// entries. An error means something is left to repair (it names the files) or a file
    /// could not be read.
    ///
    /// A marker whose two folders do not include `clips_dir`, the current clips folder, is
    /// stale (left by a switch that ended but could not remove it): it is removed without
    /// reconciling.
    pub fn repair(&self, ops: &impl MoveOps, clips_dir: Option<&Path>) -> Result<()> {
        let _guard = self.guard();
        if let Some(marker) = read_json::<MoveMarker>(&self.marker)? {
            let current = clips_dir.is_some_and(|dir| {
                same_path(dir, &marker.old_dir) || same_path(dir, &marker.new_dir)
            });
            if current {
                reconcile(ops, &marker.old_dir, &marker.new_dir)?;
            } else {
                crate::applog::warn(&format!(
                    "ignoring a stale move marker ({} -> {}): the clips folder is {}",
                    marker.old_dir.display(),
                    marker.new_dir.display(),
                    clips_dir.map_or("not set".into(), |d| d.display().to_string())
                ));
            }
            remove_if_exists(&self.marker)?;
        }
        let outstanding = self.apply_locked(ops)?;
        if !outstanding.is_empty() {
            return Err(AppError::Io(std::io::Error::other(outstanding_message(
                &outstanding,
            ))));
        }
        Ok(())
    }

    /// Tries every pending entry; returns how many still fail. Those stay in the file.
    /// - A stray copy whose original still exists is deleted (read-only or not).
    /// - Otherwise, if the file exists, its row is repointed at it. If another row already
    ///   holds the file's path, that row wins and the entry is dropped.
    /// - Entries whose file no longer exists are dropped.
    pub fn apply(&self, ops: &impl MoveOps) -> Result<usize> {
        let _guard = self.guard();
        Ok(self.apply_locked(ops)?.len())
    }

    /// The entries that still fail.
    fn apply_locked(&self, ops: &impl MoveOps) -> Result<Vec<PendingRepoint>> {
        let entries = self.load()?;
        if entries.is_empty() {
            return Ok(entries);
        }
        let keep: Vec<PendingRepoint> = entries
            .iter()
            .filter(|e| !matches!(repair_entry(ops, e), Ok(true)))
            .cloned()
            .collect();
        if keep != entries {
            self.store(&keep)?;
        }
        Ok(keep)
    }

    fn guard(&self) -> MutexGuard<'_, ()> {
        self.lock.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn load(&self) -> Result<Vec<PendingRepoint>> {
        Ok(read_json(&self.file)?.unwrap_or_default())
    }

    /// No entries left: the file is removed.
    fn store(&self, entries: &[PendingRepoint]) -> Result<()> {
        if entries.is_empty() {
            return remove_if_exists(&self.file);
        }
        write_atomic(&self.file, &to_json(&entries)?)
    }
}

/// Whether the entry is resolved (repaired, or nothing left to repair).
fn repair_entry(ops: &impl MoveOps, entry: &PendingRepoint) -> Result<bool> {
    if entry.stray_copy && entry.row.try_exists()? {
        return Ok(!entry.file.try_exists()? || remove_file_even_if_read_only(&entry.file).is_ok());
    }
    if !entry.file.try_exists()? {
        return Ok(true);
    }
    if ops.repoint(&entry.row, &entry.file).is_ok() {
        return Ok(true);
    }
    // Typically a row already at the file's path (the path is unique). That row is
    // healthy; so is the stale row if its own file exists, and if not it is an ordinary
    // row with a missing file. Either way there is nothing left to repair.
    Ok(ops.rows()?.iter().any(|r| same_path(r, &entry.file)))
}

/// How many outstanding entries an error message names.
const NAMED: usize = 5;

/// What is left to repair, for the error a refused rescan or switch shows.
fn outstanding_message(entries: &[PendingRepoint]) -> String {
    let mut lines: Vec<String> = entries
        .iter()
        .take(NAMED)
        .map(|e| {
            if e.stray_copy {
                format!(
                    "{} is an extra copy that could not be removed (the clip itself is {}); \
                     you can delete this copy yourself",
                    e.file.display(),
                    e.row.display()
                )
            } else {
                format!(
                    "{} is waiting to be matched to its library entry",
                    e.file.display()
                )
            }
        })
        .collect();
    if entries.len() > NAMED {
        lines.push(format!("and {} more", entries.len() - NAMED));
    }
    format!(
        "{} files left by an earlier move of the clips folder still need attention: {}",
        entries.len(),
        lines.join("; ")
    )
}

/// After a crashed move: points each row whose file is missing at the same relative path
/// in the other folder, if a file is there and no row holds that path yet.
fn reconcile(ops: &impl MoveOps, old_dir: &Path, new_dir: &Path) -> Result<()> {
    let rows = ops.rows()?;
    let taken: HashSet<String> = rows.iter().map(|r| key(r)).collect();
    for row in &rows {
        if row.try_exists()? {
            continue;
        }
        for (from, to) in [(old_dir, new_dir), (new_dir, old_dir)] {
            if !is_within(row, from) {
                continue;
            }
            let relative: PathBuf = row.components().skip(from.components().count()).collect();
            let target = to.join(relative);
            if target.is_file() && !taken.contains(&key(&target)) {
                ops.repoint(row, &target)?;
            }
            break;
        }
    }
    Ok(())
}

/// Records a repair in `tally`; if the pending file cannot be written, lists the file
/// under `tally.unrecorded`.
fn record(pending: &PendingRepoints, entry: PendingRepoint, tally: &mut Leftovers) {
    if entry.stray_copy {
        tally.duplicated += 1;
    } else {
        tally.unmatched += 1;
    }
    if let Err(e) = pending.add(entry.clone()) {
        crate::applog::error(&format!(
            "cannot record that {} belongs to the library entry for {}: {e}",
            entry.file.display(),
            entry.row.display()
        ));
        tally.unrecorded.push(entry.file);
    }
}

/// Repairs, then rescans `dir`. If anything is left to repair, the rescan is refused with
/// an error, so it neither deletes a stuck row nor adds its file as a new clip.
pub fn rescan_with_repairs<P: Into<crate::library::FileProbe>>(
    library: &Library,
    pending: &PendingRepoints,
    ops: &impl MoveOps,
    dir: &Path,
    probe: impl Fn(&Path) -> P,
) -> Result<bool> {
    pending.repair(ops, Some(dir)).map_err(|e| {
        AppError::Io(std::io::Error::other(format!(
            "The library cannot be rescanned yet: {e}. Overworld will try again at the next \
             rescan or start."
        )))
    })?;
    library.rescan_probing(dir, |p| probe(p).into())
}

/// Deletes a clip like [`Library::delete_clip`], its file through `recycle`. If the clip is waiting for a repair (its
/// row names a path where the file is not), the real file at the pending entry's path is
/// sent through `recycle` too and the entry is dropped, so the file does not come back as a
/// new clip. A file that another library row holds belongs to that clip and is kept.
///
/// The caller must keep rescans and moves out while this runs.
pub fn delete_clip(
    library: &Library,
    pending: &PendingRepoints,
    id: i64,
    recycle: impl Fn(&Path) -> Result<()>,
) -> Result<()> {
    let path = library.get(id)?.path;
    delete_with_repairs(library, pending, &path, &recycle, || library.delete_clip_with(id, &recycle))
}

/// Deletes a screenshot like [`Library::delete_screenshot_with`], its file through
/// `recycle`, with the same care as [`delete_clip`] for one waiting for a repair.
///
/// The caller must keep rescans and moves out while this runs.
pub fn delete_screenshot(
    library: &Library,
    pending: &PendingRepoints,
    id: i64,
    recycle: impl Fn(&Path) -> Result<()>,
) -> Result<()> {
    let path = library.get_screenshot(id)?.path;
    delete_with_repairs(library, pending, &path, &recycle, || library.delete_screenshot_with(id, &recycle))
}

/// `delete` (the row at `row` and its file), and first the real file of a pending entry
/// for `row` that no other row holds; the entry is dropped once `delete` succeeded.
fn delete_with_repairs(
    library: &Library,
    pending: &PendingRepoints,
    row: &Path,
    recycle: &impl Fn(&Path) -> Result<()>,
    delete: impl FnOnce() -> Result<()>,
) -> Result<()> {
    let waiting: Vec<PendingRepoint> = pending
        .entries()?
        .into_iter()
        .filter(|e| same_path(&e.row, row))
        .collect();
    if !waiting.is_empty() {
        let rows = LibraryMoves(library).rows()?;
        for entry in &waiting {
            let held = rows
                .iter()
                .any(|r| !same_path(r, row) && same_path(r, &entry.file));
            if !held && entry.file.try_exists()? {
                recycle(&entry.file)?;
            }
        }
    }
    delete()?;
    if !waiting.is_empty() {
        pending.remove_for_row(row)?;
    }
    Ok(())
}

// ---- small file helpers ----

fn to_json(value: &impl Serialize) -> Result<Vec<u8>> {
    serde_json::to_vec_pretty(value).map_err(|e| AppError::Io(std::io::Error::other(e.to_string())))
}

/// `None` if the file does not exist; a file that cannot be parsed is set aside and also
/// gives `None`; a file that cannot be read is an error.
fn read_json<T: DeserializeOwned>(path: &Path) -> Result<Option<T>> {
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    match serde_json::from_slice(&bytes) {
        Ok(value) => Ok(Some(value)),
        Err(_) => {
            set_aside(path);
            Ok(None)
        }
    }
}

fn set_aside(path: &Path) {
    let seconds = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let mut name = path.as_os_str().to_os_string();
    name.push(format!(".bad-{seconds}"));
    let aside = PathBuf::from(name);
    if fs::rename(path, &aside).is_err() {
        let _ = fs::copy(path, &aside);
    }
}

/// A temporary file next to it, flushed, then renamed over it.
fn write_atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let mut tmp = path.as_os_str().to_os_string();
    tmp.push(".tmp");
    let tmp = PathBuf::from(tmp);
    let written = (|| -> std::io::Result<()> {
        let mut f = fs::File::create(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
        drop(f);
        fs::rename(&tmp, path)
    })();
    if written.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    written.map_err(AppError::from)
}

fn remove_if_exists(path: &Path) -> Result<()> {
    match fs::remove_file(path) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
        _ => Ok(()),
    }
}

// ---- moving ----

/// A move that went through (every file moved and repointed). It can still be undone.
#[derive(Debug)]
pub struct Moved {
    /// `(from, to)` of each file, in the order moved.
    done: Vec<(PathBuf, PathBuf)>,
    /// The game folders the files came from.
    sources: Vec<PathBuf>,
    /// Folders in the new clips folder that this move created.
    created: Vec<PathBuf>,
}

/// What a failed move or undo left behind.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Leftovers {
    /// Files left in the folder they were moved to, with their rows pointing at them.
    pub left: usize,
    /// Stuck files: at one path, their row names another.
    pub unmatched: usize,
    /// Files in both places (the row is on the original; the other is a stray copy).
    pub duplicated: usize,
    /// Those of the stuck files and stray copies that could not be recorded in
    /// [`PendingRepoints`], so no repair will happen for them.
    pub unrecorded: Vec<PathBuf>,
}

impl Leftovers {
    /// Nothing was left behind.
    pub fn is_clean(&self) -> bool {
        self.left == 0 && self.unmatched == 0 && self.duplicated == 0
    }

    /// Clips ended up in both folders, so the move counts as split.
    fn split(&self) -> bool {
        self.left > 0 || self.unmatched > 0
    }

    fn add(&mut self, other: Leftovers) {
        self.left += other.left;
        self.unmatched += other.unmatched;
        self.duplicated += other.duplicated;
        self.unrecorded.extend(other.unrecorded);
    }

    /// The sentences about the library for an error message (not about `left`).
    pub fn note(&self) -> String {
        let mut parts = Vec::new();
        if self.unmatched > 0 {
            parts.push(format!(
                "{} clips could not be matched to their library entries yet.",
                self.unmatched
            ));
        }
        if self.duplicated > 0 {
            parts.push(format!(
                "{} clips could not be removed from the folder they were copied from and \
                 exist in both places.",
                self.duplicated
            ));
        }
        if self.unmatched + self.duplicated > self.unrecorded.len() {
            parts.push(if self.unrecorded.is_empty() {
                "Overworld will fix this at the next rescan or start.".to_string()
            } else {
                "Overworld will fix the others at the next rescan or start.".to_string()
            });
        }
        if !self.unrecorded.is_empty() {
            let names: Vec<String> = self
                .unrecorded
                .iter()
                .map(|p| p.display().to_string())
                .collect();
            parts.push(format!(
                "{} of them could not be recorded for repair and may show up as new clips \
                 without their names and tags: {}.",
                self.unrecorded.len(),
                names.join(", ")
            ));
        }
        if parts.is_empty() {
            return "Every clip is still in the library.".to_string();
        }
        parts.join(" ")
    }
}

impl Moved {
    /// Removes the emptied source folders. A folder that is not empty stays: for example,
    /// one a clip was saved into during the move.
    pub fn finish(self) {
        for source in &self.sources {
            remove_empty_dirs(source);
        }
    }

    /// Moves every file back, newest first, pointing its row back.
    pub fn undo(
        &self,
        ops: &impl MoveOps,
        journal: &MoveJournal,
        pending: &PendingRepoints,
    ) -> Leftovers {
        let mut tally = Leftovers::default();
        for (from, to) in self.done.iter().rev() {
            match transfer(ops, journal, pending, to, from, &mut tally) {
                Step::Done => {}
                // Still in the new folder, with its row.
                Step::Unchanged(_) => tally.left += 1,
                // Back in the old folder; its row is counted as unmatched.
                Step::Stuck(_) => {}
            }
        }
        for dir in &self.created {
            remove_empty_dirs(dir);
        }
        tally
    }
}

#[derive(Debug)]
pub enum MoveError {
    /// Nothing moved, or everything was moved back: all clips (the originals) are in the
    /// old folder. Stray copies may be left in the new one.
    Unchanged(AppError, Leftovers),
    /// The move failed and could not be fully undone. Clips are in both folders.
    Split(AppError, Leftovers),
}

/// Moves each game folder of `old_dir` (a first-level folder directly holding an `.mp4`)
/// into `new_dir`, merging into a folder of the same name, and repoints each file's row.
/// Nothing moves if a destination file already exists or if one folder lies inside the
/// other. The recorder's temporary files (`.overworld-*.tmp.mp4`) are left alone.
pub fn move_game_folders(
    ops: &impl MoveOps,
    journal: &MoveJournal,
    pending: &PendingRepoints,
    old_dir: &Path,
    new_dir: &Path,
) -> std::result::Result<Moved, MoveError> {
    let unchanged = |e| MoveError::Unchanged(e, Leftovers::default());
    if is_within(new_dir, old_dir) || is_within(old_dir, new_dir) {
        return Err(unchanged(AppError::InvalidInput(format!(
            "{} and {} must not be inside one another",
            old_dir.display(),
            new_dir.display()
        ))));
    }
    let sources = game_folders(old_dir).map_err(unchanged)?;
    let mut plan = Vec::new();
    let mut created = Vec::new();
    for source in &sources {
        let Some(name) = source.file_name() else {
            continue;
        };
        let target = new_dir.join(name);
        if !target.exists() {
            created.push(target.clone());
        }
        list_files(source, &target, &mut plan).map_err(unchanged)?;
    }
    if let Some((_, taken)) = plan.iter().find(|(_, to)| to.exists()) {
        return Err(unchanged(AppError::InvalidInput(format!(
            "{} already exists",
            taken.display()
        ))));
    }

    let mut moved = Moved {
        done: Vec::new(),
        sources,
        created,
    };
    let mut tally = Leftovers::default();
    for (from, to) in plan {
        let step = match to.parent().map(fs::create_dir_all) {
            Some(Err(e)) => Step::Unchanged(e.into()),
            _ => transfer(ops, journal, pending, &from, &to, &mut tally),
        };
        let error = match step {
            Step::Done => {
                moved.done.push((from, to));
                continue;
            }
            Step::Unchanged(e) => e,
            Step::Stuck(e) => {
                // In the new folder; its row is counted as unmatched.
                tally.left += 1;
                e
            }
        };
        tally.add(moved.undo(ops, journal, pending));
        return Err(if tally.split() {
            MoveError::Split(error, tally)
        } else {
            MoveError::Unchanged(error, tally)
        });
    }
    Ok(moved)
}

/// What moving one file did.
enum Step {
    /// The file is at `to`, and its row points there.
    Done,
    /// The file is at `from`, and its row points there. A stray copy at `to` may be
    /// recorded in [`PendingRepoints`] for removal.
    Unchanged(AppError),
    /// Both the repoint and the move back failed after retries: the file is at `to`, but
    /// its row still points at `from`. Recorded in [`PendingRepoints`].
    Stuck(AppError),
}

/// Moves one file and repoints its row; stuck files and stray copies are recorded and
/// counted in `tally`. The journal lock covers only the repoint and the journal entry, not
/// the copy.
fn transfer(
    ops: &impl MoveOps,
    journal: &MoveJournal,
    pending: &PendingRepoints,
    from: &Path,
    to: &Path,
    tally: &mut Leftovers,
) -> Step {
    match ops.move_file(from, to) {
        Ok(()) => {}
        Err(MoveFileError::Unchanged(e)) => return Step::Unchanged(e),
        Err(MoveFileError::Duplicated(e)) => {
            record(pending, stray(to, from), tally);
            return Step::Unchanged(e);
        }
    }
    let repoint_error = {
        let mut map = journal.lock();
        match retry(|| ops.repoint(from, to)) {
            Ok(()) => {
                map.moved.remove(&key(to));
                map.moved.insert(key(from), to.to_path_buf());
                return Step::Done;
            }
            Err(e) => e,
        }
    };
    // Put the file back where its row points.
    let mut back = Err(MoveFileError::Unchanged(AppError::InvalidInput(
        String::new(),
    )));
    for attempt in 0..TRIES {
        if attempt > 0 {
            std::thread::sleep(RETRY_PAUSE);
        }
        back = ops.move_file(to, from);
        if !matches!(back, Err(MoveFileError::Unchanged(_))) {
            break;
        }
    }
    match back {
        Ok(()) => Step::Unchanged(repoint_error),
        Err(MoveFileError::Duplicated(_)) => {
            // Back at `from`, where the row points, with a stray copy left at `to`.
            record(pending, stray(to, from), tally);
            Step::Unchanged(repoint_error)
        }
        Err(MoveFileError::Unchanged(_)) => {
            let entry = PendingRepoint {
                file: to.to_path_buf(),
                row: from.to_path_buf(),
                stray_copy: false,
            };
            record(pending, entry, tally);
            Step::Stuck(repoint_error)
        }
    }
}

fn stray(copy: &Path, original: &Path) -> PendingRepoint {
    PendingRepoint {
        file: copy.to_path_buf(),
        row: original.to_path_buf(),
        stray_copy: true,
    }
}

fn retry(mut f: impl FnMut() -> Result<()>) -> Result<()> {
    let mut result = f();
    for _ in 1..TRIES {
        if result.is_ok() {
            break;
        }
        std::thread::sleep(RETRY_PAUSE);
        result = f();
    }
    result
}

// ---- switching the clips folder ----

/// What [`switch_clips_dir`] needs from the app, so tests can supply fakes.
pub struct SwitchDeps<'a, O: MoveOps> {
    pub ops: &'a O,
    pub journal: &'a MoveJournal,
    pub pending: &'a PendingRepoints,
    /// Saves the settings with the clips folder set to the given folder.
    pub commit: &'a mut dyn FnMut(&Path) -> Result<Settings>,
    /// Rescans the given folder (with pending repairs applied first).
    pub rescan: &'a mut dyn FnMut(&Path) -> Result<bool>,
}

/// Switches the clips folder from `old_dir` to `new_dir`, first moving the game folders when
/// `move_files` is set. Refused while earlier repairs are outstanding. The outcomes:
/// - **Success:** the folder switches, the emptied old folders are removed, and the new
///   folder is rescanned.
/// - **Move undone** (`MoveError::Unchanged`): the error is returned and nothing switches.
/// - **Split:** the folder still switches to `new_dir`, no rescan runs, and the error says
///   where the clips are and how many could not be matched yet.
/// - **Settings save fails after a successful move:** the move is undone, the error is
///   returned, and the folder stays as it was.
///
/// The move marker is removed and the save redirection journal cleared when the switch
/// ends, whatever the outcome.
pub fn switch_clips_dir<O: MoveOps>(
    deps: SwitchDeps<'_, O>,
    old_dir: Option<&Path>,
    new_dir: &Path,
    move_files: bool,
) -> Result<Settings> {
    let result = switch(
        deps.ops,
        deps.journal,
        deps.pending,
        deps.commit,
        deps.rescan,
        old_dir,
        new_dir,
        move_files,
    );
    let unmarked = deps.pending.end_move();
    deps.journal.clear();
    match (result, unmarked) {
        (Err(e), Err(marker_error)) => Err(message(format!(
            "{e} The move-in-progress note could not be removed ({marker_error}); Overworld \
             will remove it at the next rescan or start."
        ))),
        (result, _) => result,
    }
}

fn message(text: String) -> AppError {
    AppError::Io(std::io::Error::other(text))
}

#[allow(clippy::too_many_arguments)]
fn switch<O: MoveOps>(
    ops: &O,
    journal: &MoveJournal,
    pending: &PendingRepoints,
    commit: &mut dyn FnMut(&Path) -> Result<Settings>,
    rescan: &mut dyn FnMut(&Path) -> Result<bool>,
    old_dir: Option<&Path>,
    new_dir: &Path,
    move_files: bool,
) -> Result<Settings> {
    // A stuck file must not be moved again before its row is repaired: its row would then
    // be lost.
    pending.repair(ops, old_dir).map_err(|e| {
        message(format!(
            "The clips folder cannot be changed yet: {e}. Try again after a rescan."
        ))
    })?;

    let mut moved = None;
    let mut split = None;
    if move_files {
        if let Some(old) = old_dir.filter(|old| old.is_dir()) {
            pending.begin_move(old, new_dir)?;
            match move_game_folders(ops, journal, pending, old, new_dir) {
                Ok(done) => moved = Some((done, old)),
                Err(MoveError::Unchanged(e, leftovers)) => {
                    if leftovers.is_clean() && leftovers.unrecorded.is_empty() {
                        return Err(e);
                    }
                    return Err(message(format!(
                        "Moving the clips failed ({e}); the clips are still in {}. {}",
                        old.display(),
                        leftovers.note()
                    )));
                }
                Err(MoveError::Split(e, leftovers)) => split = Some((old, e, leftovers)),
            }
        }
    }

    let committed = commit(new_dir);

    if let Some((old, error, leftovers)) = split {
        let now = if committed.is_ok() { new_dir } else { old };
        return Err(message(format!(
            "Moving the clips failed ({error}) and could not be fully undone: some clips \
             remain in {} and others are in {}. The clips folder is now {}. {}",
            old.display(),
            new_dir.display(),
            now.display(),
            leftovers.note()
        )));
    }
    let saved = match committed {
        Ok(saved) => saved,
        Err(e) => {
            if let Some((done, old)) = moved {
                let undo = done.undo(ops, journal, pending);
                if !undo.is_clean() || !undo.unrecorded.is_empty() {
                    let mut text = format!(
                        "The clips folder could not be switched ({e}); it is still {}.",
                        old.display()
                    );
                    if undo.left > 0 {
                        text.push_str(&format!(
                            " {} clips could not be moved back and remain in {}, still in \
                             the library.",
                            undo.left,
                            new_dir.display()
                        ));
                    }
                    text.push(' ');
                    text.push_str(&undo.note());
                    return Err(message(text));
                }
            }
            return Err(e);
        }
    };
    if let Some((done, _)) = moved {
        done.finish();
    }
    // Logged on failure; `switch_clips_dir` tries again when the switch ends.
    let _ = pending.end_move();
    // The folder has switched either way; a failed rescan only delays the library.
    if let Err(e) = rescan(new_dir) {
        crate::applog::warn(&format!("rescan of {} failed: {e}", new_dir.display()));
    }
    Ok(saved)
}

// ---- file helpers ----

/// First-level folders of `dir` that directly contain at least one `.mp4` file.
fn game_folders(dir: &Path) -> Result<Vec<PathBuf>> {
    let mut folders = Vec::new();
    for entry in fs::read_dir(dir)? {
        let path = entry?.path();
        if path.is_dir() && (contains_mp4(&path) || contains_screenshots(&path)) {
            folders.push(path);
        }
    }
    Ok(folders)
}

fn contains_mp4(dir: &Path) -> bool {
    fs::read_dir(dir).into_iter().flatten().flatten().any(|e| {
        let p = e.path();
        p.is_file() && p.extension().is_some_and(|x| x.eq_ignore_ascii_case("mp4"))
    })
}

/// Whether `dir` is a game folder by its screenshots: a `Screenshots` folder with a picture
/// (a game with screenshots and no clips yet).
fn contains_screenshots(dir: &Path) -> bool {
    let shots = dir.join(crate::screenshot::FOLDER);
    fs::read_dir(shots).into_iter().flatten().flatten().any(|e| crate::screenshot::is_screenshot_path(&e.path()))
}

/// Appends `(file, same place under dst)` for every file under `src` except the recorder's
/// temporary files.
fn list_files(src: &Path, dst: &Path, plan: &mut Vec<(PathBuf, PathBuf)>) -> Result<()> {
    for entry in fs::read_dir(src)? {
        let path = entry?.path();
        let Some(name) = path.file_name() else {
            continue;
        };
        let target = dst.join(name);
        if path.is_dir() {
            list_files(&path, &target, plan)?;
        } else if !is_recorder_temp(&path) {
            plan.push((path, target));
        }
    }
    Ok(())
}

/// Removes `dir` and its subfolders, deepest first, as far as they are empty.
fn remove_empty_dirs(dir: &Path) {
    for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
        let path = entry.path();
        if path.is_dir() {
            remove_empty_dirs(&path);
        }
    }
    // Fails, as intended, while anything is left inside.
    let _ = fs::remove_dir(dir);
}

/// Renames, or copies then deletes when the destination is on another drive. Never
/// overwrites. A partial copy is removed. If the source cannot be deleted after copying,
/// the copy is removed (`Unchanged`); if that fails too, the file is in both places
/// (`Duplicated`).
pub fn move_file(from: &Path, to: &Path) -> std::result::Result<(), MoveFileError> {
    if to.exists() {
        return Err(MoveFileError::Unchanged(AppError::InvalidInput(format!(
            "{} already exists",
            to.display()
        ))));
    }
    if fs::rename(from, to).is_ok() {
        return Ok(());
    }
    copy_then_delete(from, to)
}

/// The cross-drive half of [`move_file`]: copies, then deletes the source.
fn copy_then_delete(from: &Path, to: &Path) -> std::result::Result<(), MoveFileError> {
    if let Err(e) = fs::copy(from, to) {
        let _ = remove_file_even_if_read_only(to);
        return Err(MoveFileError::Unchanged(e.into()));
    }
    // The copy keeps the attributes `fs::copy` gave it, read-only included.
    if let Err(e) = remove_file_even_if_read_only(from) {
        return Err(if remove_file_even_if_read_only(to).is_ok() {
            MoveFileError::Unchanged(e.into())
        } else {
            MoveFileError::Duplicated(e.into())
        });
    }
    Ok(())
}

/// Deletes a file. If that is refused and the file is read-only, clears the attribute and
/// tries once more; if that fails too, the attribute is put back.
fn remove_file_even_if_read_only(path: &Path) -> std::io::Result<()> {
    let error = match fs::remove_file(path) {
        Ok(()) => return Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => e,
        Err(e) => return Err(e),
    };
    let Ok(read_only) = fs::metadata(path).map(|m| m.permissions()) else {
        return Err(error);
    };
    if !read_only.readonly() {
        return Err(error);
    }
    let mut writable = read_only.clone();
    // Windows only: this clears the read-only attribute (no Unix mode bits involved).
    #[allow(clippy::permissions_set_readonly_false)]
    writable.set_readonly(false);
    fs::set_permissions(path, writable)?;
    fs::remove_file(path).inspect_err(|_| {
        let _ = fs::set_permissions(path, read_only);
    })
}

/// Whether `inner` is `outer` or below it, comparing case-insensitively as Windows does.
pub fn is_within(inner: &Path, outer: &Path) -> bool {
    let key = |p: &Path| -> Vec<String> {
        p.components()
            .map(|c| c.as_os_str().to_string_lossy().to_lowercase())
            .collect()
    };
    let (inner, outer) = (key(inner), key(outer));
    inner.len() >= outer.len() && inner[..outer.len()] == outer[..]
}

pub fn same_path(a: &Path, b: &Path) -> bool {
    is_within(a, b) && is_within(b, a)
}

fn key(path: &Path) -> String {
    path.to_string_lossy().to_lowercase()
}

#[cfg(test)]
mod tests;
