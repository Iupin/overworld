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
//! - **Stuck files.** If both the repoint and the move back keep failing, the file is
//!   "stuck": it sits at one path while its row names another. Every such pair goes into
//!   [`PendingRepoints`], a small file in the app data folder.
//!   - [`rescan_with_repairs`] applies the pending repoints before any rescan, and the app
//!     also applies them at startup.
//!   - While any repair still fails, the rescan is skipped. So it neither deletes the
//!     stuck row nor inserts the stuck file as a fresh row.
//! - **Source folders.** They are removed only once empty, bottom-up with `remove_dir`. A
//!   clip saved into a source folder during the move is never deleted.
//! - **Saves during a move.** [`MoveJournal`] records where moved files went. The save flow
//!   adds a clip under the journal lock, at the place the journal says its file is now. A
//!   file's repoint and journal entry happen under that lock too, but the file copy itself
//!   does not.
//!   - Save adds first: the move's repoint, which works by path, then carries the new row
//!     along.
//!   - Repoint first: the save finds the journal entry and adds the row at the new path.

use std::collections::HashMap;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::error::{AppError, Result};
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

/// The two effects of moving one clip, so tests can make either fail.
pub trait MoveOps {
    /// Moves one file. Never overwrites. On error, see [`MoveFileError`] for where the file is.
    fn move_file(&self, from: &Path, to: &Path) -> std::result::Result<(), MoveFileError>;
    /// Points the library row of the file at `from` (if any) at `to`.
    fn repoint(&self, from: &Path, to: &Path) -> Result<()>;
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

// ---- pending repoints ----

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

/// The stuck files of failed moves, kept in a file so they are repaired even after a
/// restart.
pub struct PendingRepoints {
    file: PathBuf,
    lock: Mutex<()>,
}

impl PendingRepoints {
    pub fn new(file: PathBuf) -> Self {
        PendingRepoints {
            file,
            lock: Mutex::new(()),
        }
    }

    /// Adds an entry.
    pub fn add(&self, entry: PendingRepoint) -> Result<()> {
        let _guard = self.guard();
        let mut entries = self.load();
        entries.push(entry);
        self.store(&entries)
    }

    /// The entries. A missing file means none. A file that cannot be read or parsed is
    /// renamed aside (`<name>.bad-<unix seconds>`) and counts as none.
    pub fn entries(&self) -> Vec<PendingRepoint> {
        let _guard = self.guard();
        self.load()
    }

    /// Tries every repair:
    /// - a stray copy whose original still exists is deleted;
    /// - otherwise, if the file exists, its row is repointed at it;
    /// - entries whose file no longer exists are dropped.
    ///
    /// Returns how many entries still fail. Those stay in the file.
    pub fn apply(&self, ops: &impl MoveOps) -> usize {
        let _guard = self.guard();
        let entries = self.load();
        if entries.is_empty() {
            return 0;
        }
        let keep: Vec<PendingRepoint> = entries
            .iter()
            .filter(|e| !repair(ops, e))
            .cloned()
            .collect();
        if keep != entries {
            if let Err(e) = self.store(&keep) {
                eprintln!("cannot update {}: {e}", self.file.display());
            }
        }
        keep.len()
    }

    fn guard(&self) -> MutexGuard<'_, ()> {
        self.lock.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn load(&self) -> Vec<PendingRepoint> {
        let bytes = match fs::read(&self.file) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Vec::new(),
            Err(_) => {
                self.set_aside();
                return Vec::new();
            }
        };
        serde_json::from_slice(&bytes).unwrap_or_else(|_| {
            self.set_aside();
            Vec::new()
        })
    }

    fn set_aside(&self) {
        let seconds = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        let mut name = self.file.as_os_str().to_os_string();
        name.push(format!(".bad-{seconds}"));
        let aside = PathBuf::from(name);
        if fs::rename(&self.file, &aside).is_err() {
            let _ = fs::copy(&self.file, &aside);
        }
    }

    /// Writes atomically: a temporary file next to it, flushed, then renamed over it. No
    /// entries left: the file is removed.
    fn store(&self, entries: &[PendingRepoint]) -> Result<()> {
        if entries.is_empty() {
            return match fs::remove_file(&self.file) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
                _ => Ok(()),
            };
        }
        let json = serde_json::to_vec_pretty(entries)
            .map_err(|e| AppError::Io(std::io::Error::other(e.to_string())))?;
        if let Some(parent) = self.file.parent() {
            fs::create_dir_all(parent)?;
        }
        let mut tmp = self.file.as_os_str().to_os_string();
        tmp.push(".tmp");
        let tmp = PathBuf::from(tmp);
        let written = (|| -> std::io::Result<()> {
            let mut f = fs::File::create(&tmp)?;
            f.write_all(&json)?;
            f.sync_all()?;
            drop(f);
            fs::rename(&tmp, &self.file)
        })();
        if written.is_err() {
            let _ = fs::remove_file(&tmp);
        }
        written.map_err(AppError::from)
    }
}

/// Whether the entry is resolved (repaired, or nothing left to repair).
fn repair(ops: &impl MoveOps, entry: &PendingRepoint) -> bool {
    if entry.stray_copy && entry.row.is_file() {
        return !entry.file.exists() || fs::remove_file(&entry.file).is_ok();
    }
    if !entry.file.is_file() {
        return true;
    }
    ops.repoint(&entry.row, &entry.file).is_ok()
}

/// Records a pending repair; if even that fails, says so on stderr (the caller's error
/// message already reports the unmatched clip).
fn record(pending: &PendingRepoints, entry: PendingRepoint) {
    if let Err(e) = pending.add(entry.clone()) {
        eprintln!(
            "cannot record that {} belongs to the library entry for {}: {e}",
            entry.file.display(),
            entry.row.display()
        );
    }
}

/// Applies pending repairs, then rescans `dir`. While a repair still fails, the rescan is
/// skipped (returns `Ok(false)`), so it neither deletes a stuck row nor adds its file as a
/// new clip.
pub fn rescan_with_repairs(
    library: &Library,
    pending: &PendingRepoints,
    ops: &impl MoveOps,
    dir: &Path,
    probe: impl Fn(&Path) -> Option<i64>,
) -> Result<bool> {
    let outstanding = pending.apply(ops);
    if outstanding > 0 {
        eprintln!(
            "rescan of {} postponed: {outstanding} clips still wait to be matched to their library entries",
            dir.display()
        );
        return Ok(false);
    }
    library.rescan(dir, probe)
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

/// What [`Moved::undo`] could not put back.
#[derive(Debug, Default, Clone, Copy, PartialEq)]
pub struct UndoReport {
    /// Files left in the new folder (their rows point at them).
    pub left: usize,
    /// Stuck files, recorded in [`PendingRepoints`].
    pub unmatched: usize,
}

impl UndoReport {
    pub fn complete(&self) -> bool {
        self.left == 0 && self.unmatched == 0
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
    ) -> UndoReport {
        let mut report = UndoReport::default();
        for (from, to) in self.done.iter().rev() {
            match transfer(ops, journal, pending, to, from) {
                Step::Done => {}
                Step::Unchanged(_) => report.left += 1,
                Step::Stuck(_) => report.unmatched += 1,
            }
        }
        for dir in &self.created {
            remove_empty_dirs(dir);
        }
        report
    }
}

#[derive(Debug)]
pub enum MoveError {
    /// Nothing moved, or everything was moved back: all clips are still in the old folder.
    Unchanged(AppError),
    /// The move failed and could not be fully undone. Clips are in both folders.
    /// - `left`: files left in the new folder, with rows pointing at them.
    /// - `unmatched`: stuck files, recorded in [`PendingRepoints`].
    Split {
        error: AppError,
        left: usize,
        unmatched: usize,
    },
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
    if is_within(new_dir, old_dir) || is_within(old_dir, new_dir) {
        return Err(MoveError::Unchanged(AppError::InvalidInput(format!(
            "{} and {} must not be inside one another",
            old_dir.display(),
            new_dir.display()
        ))));
    }
    let sources = game_folders(old_dir).map_err(MoveError::Unchanged)?;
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
        list_files(source, &target, &mut plan).map_err(MoveError::Unchanged)?;
    }
    if let Some((_, taken)) = plan.iter().find(|(_, to)| to.exists()) {
        return Err(MoveError::Unchanged(AppError::InvalidInput(format!(
            "{} already exists",
            taken.display()
        ))));
    }

    let mut moved = Moved {
        done: Vec::new(),
        sources,
        created,
    };
    for (from, to) in plan {
        let step = match to.parent().map(fs::create_dir_all) {
            Some(Err(e)) => Step::Unchanged(e.into()),
            _ => transfer(ops, journal, pending, &from, &to),
        };
        let (error, stuck) = match step {
            Step::Done => {
                moved.done.push((from, to));
                continue;
            }
            Step::Unchanged(e) => (e, 0),
            Step::Stuck(e) => (e, 1),
        };
        let undo = moved.undo(ops, journal, pending);
        let (left, unmatched) = (undo.left + stuck, undo.unmatched + stuck);
        return Err(if left == 0 && unmatched == 0 {
            MoveError::Unchanged(error)
        } else {
            MoveError::Split {
                error,
                left,
                unmatched,
            }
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

/// Moves one file and repoints its row. The journal lock covers only the repoint and the
/// journal entry, not the copy.
fn transfer(
    ops: &impl MoveOps,
    journal: &MoveJournal,
    pending: &PendingRepoints,
    from: &Path,
    to: &Path,
) -> Step {
    match ops.move_file(from, to) {
        Ok(()) => {}
        Err(MoveFileError::Unchanged(e)) => return Step::Unchanged(e),
        Err(MoveFileError::Duplicated(e)) => {
            record_stray(pending, to, from);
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
            // Back at `from` (which counts), with a stray copy left at `to`.
            record_stray(pending, to, from);
            Step::Unchanged(repoint_error)
        }
        Err(MoveFileError::Unchanged(_)) => {
            record(
                pending,
                PendingRepoint {
                    file: to.to_path_buf(),
                    row: from.to_path_buf(),
                    stray_copy: false,
                },
            );
            Step::Stuck(repoint_error)
        }
    }
}

fn record_stray(pending: &PendingRepoints, copy: &Path, original: &Path) {
    record(
        pending,
        PendingRepoint {
            file: copy.to_path_buf(),
            row: original.to_path_buf(),
            stray_copy: true,
        },
    );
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
/// `move_files` is set. The outcomes:
/// - **Success:** the folder switches, the emptied old folders are removed, and the new
///   folder is rescanned.
/// - **Move undone** (`MoveError::Unchanged`): the error is returned and nothing switches.
/// - **Split:** the folder still switches to `new_dir`, no rescan runs, and the error says
///   where the clips are and how many could not be matched yet.
/// - **Settings save fails after a successful move:** the move is undone, the error is
///   returned, and the folder stays as it was.
///
/// The save redirection journal is cleared when the switch ends, whatever the outcome.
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
    deps.journal.clear();
    result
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
    let mut moved = None;
    let mut split = None;
    if move_files {
        if let Some(old) = old_dir.filter(|old| old.is_dir()) {
            match move_game_folders(ops, journal, pending, old, new_dir) {
                Ok(done) => moved = Some(done),
                Err(MoveError::Unchanged(e)) => return Err(e),
                Err(MoveError::Split {
                    error, unmatched, ..
                }) => split = Some((old.to_path_buf(), error, unmatched)),
            }
        }
    }

    let committed = commit(new_dir);

    if let Some((old, error, unmatched)) = split {
        let now = if committed.is_ok() {
            new_dir
        } else {
            old.as_path()
        };
        return Err(AppError::Io(std::io::Error::other(format!(
            "Moving the clips failed ({error}) and could not be fully undone: some clips \
             remain in {} and others are in {}. The clips folder is now {}. {}",
            old.display(),
            new_dir.display(),
            now.display(),
            library_note(unmatched)
        ))));
    }
    let saved = match committed {
        Ok(saved) => saved,
        Err(e) => {
            if let Some(done) = moved {
                let undo = done.undo(ops, journal, pending);
                if !undo.complete() {
                    return Err(AppError::Io(std::io::Error::other(format!(
                        "The clips folder could not be switched ({e}), and {} clips could not \
                         be moved back; they remain in {}. {}",
                        undo.left + undo.unmatched,
                        new_dir.display(),
                        library_note(undo.unmatched)
                    ))));
                }
            }
            return Err(e);
        }
    };
    if let Some(done) = moved {
        done.finish();
    }
    // The folder has switched either way; a failed rescan only delays the library.
    if let Err(e) = rescan(new_dir) {
        eprintln!("rescan of {} failed: {e}", new_dir.display());
    }
    Ok(saved)
}

fn library_note(unmatched: usize) -> String {
    if unmatched == 0 {
        "Every clip is still in the library.".to_string()
    } else {
        format!(
            "{unmatched} clips could not be matched to their library entries yet; Overworld \
             will fix them at the next rescan or start."
        )
    }
}

// ---- file helpers ----

/// First-level folders of `dir` that directly contain at least one `.mp4` file.
fn game_folders(dir: &Path) -> Result<Vec<PathBuf>> {
    let mut folders = Vec::new();
    for entry in fs::read_dir(dir)? {
        let path = entry?.path();
        if path.is_dir() && contains_mp4(&path) {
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

/// `.overworld-<...>.tmp.mp4`, a clip or remix still being written.
fn is_recorder_temp(path: &Path) -> bool {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    name.starts_with(".overworld-") && name.ends_with(".tmp.mp4")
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
    if let Err(e) = fs::copy(from, to) {
        let _ = fs::remove_file(to);
        return Err(MoveFileError::Unchanged(e.into()));
    }
    if let Err(e) = fs::remove_file(from) {
        return Err(if fs::remove_file(to).is_ok() {
            MoveFileError::Unchanged(e.into())
        } else {
            MoveFileError::Duplicated(e.into())
        });
    }
    Ok(())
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
