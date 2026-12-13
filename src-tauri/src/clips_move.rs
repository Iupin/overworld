//! Moving the game folders of the clips folder into a new clips folder, with the library
//! following every file.
//!
//! Invariant: no failure deletes a library row or leaves it pointing away from its file,
//! except when the database and the file system fail together (see [`Step::Stuck`]).
//! - Files move one at a time. Each file's row is repointed right after its file has
//!   moved. If the repoint fails, the file is moved back.
//! - Any failure undoes the whole move, newest file first. A file that cannot be moved
//!   back stays where it is, with its row pointing at it. The result is then
//!   [`MoveError::Split`]: clips are in both folders, but every row is still correct.
//! - Source folders are removed only once empty, bottom-up with `remove_dir`. So a clip
//!   saved into a source folder during the move is never deleted.
//! - [`MoveJournal`] records where moved files went. The save flow reads it (under the same
//!   lock that each file's move-and-repoint holds) to add a clip at the place its file
//!   is now.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};

use crate::error::{AppError, Result};
use crate::library::Library;

/// The two effects of moving one clip, so tests can make either fail.
pub trait MoveOps {
    /// Moves one file. On error the file is still at `from`, and only there.
    fn move_file(&self, from: &Path, to: &Path) -> Result<()>;
    /// Points the library row of the file at `from` (if any) at `to`.
    fn repoint(&self, from: &Path, to: &Path) -> Result<()>;
}

/// The real [`MoveOps`]: the file system and the library.
pub struct LibraryMoves<'a>(pub &'a Library);

impl MoveOps for LibraryMoves<'_> {
    fn move_file(&self, from: &Path, to: &Path) -> Result<()> {
        move_file(from, to)
    }

    fn repoint(&self, from: &Path, to: &Path) -> Result<()> {
        self.0.repoint_file(from, to)
    }
}

/// Where files moved by the current (or last) move went, keyed by their lowercased
/// former path. Its lock is held for each file's move-and-repoint.
#[derive(Default)]
pub struct MoveJournal(Mutex<HashMap<String, PathBuf>>);

impl MoveJournal {
    /// Forgets earlier moves; called when a new move starts.
    pub fn clear(&self) {
        self.lock().clear();
    }

    /// Runs `f` with the place where the file saved at `path` is now. No file moves while
    /// `f` runs, so a row added by `f` points at the file.
    pub fn with_current_path<T>(&self, path: &Path, f: impl FnOnce(&Path) -> T) -> T {
        let map = self.lock();
        let current = map
            .get(&key(path))
            .cloned()
            .unwrap_or_else(|| path.to_path_buf());
        f(&current)
    }

    fn lock(&self) -> MutexGuard<'_, HashMap<String, PathBuf>> {
        self.0.lock().unwrap_or_else(|p| p.into_inner())
    }
}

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

impl Moved {
    /// Removes the emptied source folders. A folder that is not empty stays: for example,
    /// one a clip was saved into during the move.
    pub fn finish(self) {
        for source in &self.sources {
            remove_empty_dirs(source);
        }
    }

    /// Moves every file back, newest first, pointing its row back. Returns how many files
    /// could not be put back (0 = fully undone). Those stay in the new folder, and their
    /// rows point there.
    pub fn undo(&self, ops: &impl MoveOps, journal: &MoveJournal) -> usize {
        let mut left = 0;
        for (from, to) in self.done.iter().rev() {
            if !matches!(transfer(ops, journal, to, from), Step::Done) {
                left += 1;
            }
        }
        for dir in &self.created {
            remove_empty_dirs(dir);
        }
        left
    }
}

#[derive(Debug)]
pub enum MoveError {
    /// Nothing moved, or everything was moved back: all clips are still in the old folder.
    Unchanged(AppError),
    /// The move failed and could not be fully undone. Clips are in both folders, and their
    /// rows point at where each file is.
    Split(AppError),
}

/// Moves each game folder of `old_dir` (a first-level folder directly holding an `.mp4`)
/// into `new_dir`, merging into a folder of the same name, and repoints each file's row.
/// Nothing moves if a destination file already exists or if one folder lies inside the
/// other. The recorder's temporary files (`.overworld-*.tmp.mp4`) are left alone.
pub fn move_game_folders(
    ops: &impl MoveOps,
    journal: &MoveJournal,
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
            _ => transfer(ops, journal, &from, &to),
        };
        match step {
            Step::Done => moved.done.push((from, to)),
            Step::Unchanged(e) => {
                let left = moved.undo(ops, journal);
                return Err(if left == 0 {
                    MoveError::Unchanged(e)
                } else {
                    MoveError::Split(e)
                });
            }
            Step::Stuck(e) => {
                moved.undo(ops, journal);
                return Err(MoveError::Split(e));
            }
        }
    }
    Ok(moved)
}

/// What moving one file did.
enum Step {
    /// The file is at `to`, and its row points there.
    Done,
    /// The file is still at `from`, and its row still points there.
    Unchanged(AppError),
    /// The repoint failed and so did moving the file back: the file is at `to`, but its
    /// row still points at `from`. Only reachable when the database and the file system
    /// both fail.
    Stuck(AppError),
}

/// Moves one file and repoints its row, holding the journal lock throughout.
fn transfer(ops: &impl MoveOps, journal: &MoveJournal, from: &Path, to: &Path) -> Step {
    let mut map = journal.lock();
    if let Err(e) = ops.move_file(from, to) {
        return Step::Unchanged(e);
    }
    if let Err(e) = ops.repoint(from, to) {
        return match ops.move_file(to, from) {
            Ok(()) => Step::Unchanged(e),
            Err(_) => Step::Stuck(e),
        };
    }
    map.remove(&key(to));
    map.insert(key(from), to.to_path_buf());
    Step::Done
}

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
/// overwrites. On error the file is at `from` only: a partial or extra copy is removed.
pub fn move_file(from: &Path, to: &Path) -> Result<()> {
    if to.exists() {
        return Err(AppError::InvalidInput(format!(
            "{} already exists",
            to.display()
        )));
    }
    if fs::rename(from, to).is_ok() {
        return Ok(());
    }
    if let Err(e) = fs::copy(from, to) {
        let _ = fs::remove_file(to);
        return Err(e.into());
    }
    if let Err(e) = fs::remove_file(from) {
        let _ = fs::remove_file(to);
        return Err(e.into());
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
mod tests {
    use super::*;
    use std::cell::Cell;

    fn clip_file(dir: &Path, folder: &str, name: &str) -> PathBuf {
        let folder = dir.join(folder);
        fs::create_dir_all(&folder).unwrap();
        let path = folder.join(name);
        fs::write(&path, b"mp4").unwrap();
        path
    }

    /// Two games with two clips each, all in the library.
    fn library_with_clips(old: &Path) -> Library {
        clip_file(old, "Hades", "Hades 1.mp4");
        clip_file(old, "Hades", "Hades 2.mp4");
        clip_file(old, "东方", "东方 1.mp4");
        clip_file(old, "东方", "东方 2.mp4");
        let library = Library::open_in_memory().unwrap();
        library.rescan(old, |_| Some(1000)).unwrap();
        library
    }

    /// The invariant: every row points at an existing file, and no row was lost.
    fn assert_rows_match_files(library: &Library, expected_rows: usize) {
        let clips = library.list_clips().unwrap();
        assert_eq!(clips.len(), expected_rows, "rows lost or added");
        for clip in clips {
            assert!(
                clip.path.is_file(),
                "row points at a missing file: {:?}",
                clip.path
            );
        }
    }

    fn files_under(dir: &Path) -> usize {
        let mut plan = Vec::new();
        if dir.exists() {
            list_files(dir, dir, &mut plan).unwrap();
        }
        plan.len()
    }

    /// [`LibraryMoves`] with failures injected by call number (0-based, counted separately
    /// for moves and repoints) and a hook run before each move.
    struct Faulty<'a> {
        real: LibraryMoves<'a>,
        moves: Cell<usize>,
        repoints: Cell<usize>,
        fail_move: Box<dyn Fn(usize) -> bool + 'a>,
        fail_repoint: Box<dyn Fn(usize) -> bool + 'a>,
        before_move: Box<dyn Fn(usize) + 'a>,
    }

    impl<'a> Faulty<'a> {
        fn new(library: &'a Library) -> Self {
            Faulty {
                real: LibraryMoves(library),
                moves: Cell::new(0),
                repoints: Cell::new(0),
                fail_move: Box::new(|_| false),
                fail_repoint: Box::new(|_| false),
                before_move: Box::new(|_| {}),
            }
        }
    }

    impl MoveOps for Faulty<'_> {
        fn move_file(&self, from: &Path, to: &Path) -> Result<()> {
            let n = self.moves.get();
            self.moves.set(n + 1);
            (self.before_move)(n);
            if (self.fail_move)(n) {
                return Err(AppError::Io(std::io::Error::other(format!(
                    "move {n} failed"
                ))));
            }
            self.real.move_file(from, to)
        }

        fn repoint(&self, from: &Path, to: &Path) -> Result<()> {
            let n = self.repoints.get();
            self.repoints.set(n + 1);
            if (self.fail_repoint)(n) {
                return Err(AppError::Io(std::io::Error::other(format!(
                    "repoint {n} failed"
                ))));
            }
            self.real.repoint(from, to)
        }
    }

    #[test]
    fn game_folders_move_and_the_library_follows() {
        let old = tempfile::tempdir().unwrap();
        let new = tempfile::tempdir().unwrap();
        let library = library_with_clips(old.path());
        fs::create_dir_all(old.path().join("Unrelated")).unwrap();
        fs::write(old.path().join("Unrelated").join("notes.txt"), b"x").unwrap();

        let moved = move_game_folders(
            &LibraryMoves(&library),
            &MoveJournal::default(),
            old.path(),
            new.path(),
        )
        .unwrap();
        moved.finish();

        assert!(new.path().join("Hades").join("Hades 1.mp4").is_file());
        assert!(new.path().join("东方").join("东方 2.mp4").is_file());
        assert!(!old.path().join("Hades").exists(), "emptied folder removed");
        assert!(!old.path().join("东方").exists());
        assert!(old.path().join("Unrelated").join("notes.txt").is_file());
        assert_rows_match_files(&library, 4);
        for clip in library.list_clips().unwrap() {
            assert!(clip.path.starts_with(new.path()), "{:?}", clip.path);
        }
    }

    #[test]
    fn merges_into_an_existing_game_folder_but_never_overwrites() {
        let old = tempfile::tempdir().unwrap();
        let new = tempfile::tempdir().unwrap();
        clip_file(old.path(), "Hades", "Hades 1.mp4");
        clip_file(new.path(), "Hades", "Hades 2.mp4");
        let library = Library::open_in_memory().unwrap();
        let journal = MoveJournal::default();
        move_game_folders(&LibraryMoves(&library), &journal, old.path(), new.path())
            .unwrap()
            .finish();
        assert!(new.path().join("Hades").join("Hades 1.mp4").is_file());
        assert!(new.path().join("Hades").join("Hades 2.mp4").is_file());

        let old = tempfile::tempdir().unwrap();
        let original = clip_file(old.path(), "Hades", "Hades 2.mp4");
        let err = move_game_folders(&LibraryMoves(&library), &journal, old.path(), new.path())
            .unwrap_err();
        assert!(
            matches!(err, MoveError::Unchanged(AppError::InvalidInput(_))),
            "{err:?}"
        );
        assert!(original.is_file(), "nothing moved on a collision");
    }

    #[test]
    fn move_into_own_subfolder_is_rejected() {
        let old = tempfile::tempdir().unwrap();
        clip_file(old.path(), "Hades", "Hades 1.mp4");
        let library = Library::open_in_memory().unwrap();
        let inner = old.path().join("Sub");
        assert!(matches!(
            move_game_folders(
                &LibraryMoves(&library),
                &MoveJournal::default(),
                old.path(),
                &inner
            ),
            Err(MoveError::Unchanged(AppError::InvalidInput(_)))
        ));
    }

    #[test]
    fn a_move_failing_partway_is_rolled_back_completely() {
        let old = tempfile::tempdir().unwrap();
        let new = tempfile::tempdir().unwrap();
        let library = library_with_clips(old.path());
        let before = library.list_clips().unwrap();
        let mut ops = Faulty::new(&library);
        ops.fail_move = Box::new(|n| n == 2); // the third file (second game folder)

        let err =
            move_game_folders(&ops, &MoveJournal::default(), old.path(), new.path()).unwrap_err();

        assert!(matches!(err, MoveError::Unchanged(_)), "{err:?}");
        assert_eq!(
            library.list_clips().unwrap(),
            before,
            "rows back where they were"
        );
        assert_rows_match_files(&library, 4);
        assert_eq!(files_under(old.path()), 4);
        assert_eq!(files_under(new.path()), 0);
    }

    #[test]
    fn a_repoint_failing_partway_moves_that_file_back_and_rolls_back() {
        let old = tempfile::tempdir().unwrap();
        let new = tempfile::tempdir().unwrap();
        let library = library_with_clips(old.path());
        let before = library.list_clips().unwrap();
        let mut ops = Faulty::new(&library);
        ops.fail_repoint = Box::new(|n| n == 1);

        let err =
            move_game_folders(&ops, &MoveJournal::default(), old.path(), new.path()).unwrap_err();

        assert!(matches!(err, MoveError::Unchanged(_)), "{err:?}");
        assert_eq!(library.list_clips().unwrap(), before);
        assert_eq!(files_under(old.path()), 4);
        assert_eq!(files_under(new.path()), 0);
    }

    #[test]
    fn a_failed_rollback_leaves_a_split_with_every_row_on_its_file() {
        let old = tempfile::tempdir().unwrap();
        let new = tempfile::tempdir().unwrap();
        let library = library_with_clips(old.path());
        let mut ops = Faulty::new(&library);
        // Moves 0 and 1 succeed, move 2 fails; undo: move 3 (file 1 back) ok, move 4 (file 0
        // back) fails.
        ops.fail_move = Box::new(|n| n == 2 || n == 4);

        let err =
            move_game_folders(&ops, &MoveJournal::default(), old.path(), new.path()).unwrap_err();

        assert!(matches!(err, MoveError::Split(_)), "{err:?}");
        assert_rows_match_files(&library, 4);
        assert_eq!(files_under(old.path()), 3);
        assert_eq!(files_under(new.path()), 1);
    }

    #[test]
    fn undo_after_success_puts_everything_back() {
        let old = tempfile::tempdir().unwrap();
        let new = tempfile::tempdir().unwrap();
        let library = library_with_clips(old.path());
        let before = library.list_clips().unwrap();
        let ops = LibraryMoves(&library);
        let journal = MoveJournal::default();
        let moved = move_game_folders(&ops, &journal, old.path(), new.path()).unwrap();
        assert_eq!(moved.undo(&ops, &journal), 0);
        assert_eq!(library.list_clips().unwrap(), before);
        assert_eq!(files_under(old.path()), 4);
        assert!(
            !new.path().join("Hades").exists(),
            "created folders removed"
        );
    }

    #[test]
    fn a_clip_saved_into_the_source_during_the_move_survives() {
        let old = tempfile::tempdir().unwrap();
        let new = tempfile::tempdir().unwrap();
        let library = library_with_clips(old.path());
        let late = old.path().join("Hades").join("Hades 3.mp4");
        let mut ops = Faulty::new(&library);
        let late_clip = late.clone();
        // A save finishing after the folder was listed, while files are moving.
        ops.before_move = Box::new(move |n| {
            if n == 1 {
                fs::write(&late_clip, b"new clip").unwrap();
            }
        });

        let moved =
            move_game_folders(&ops, &MoveJournal::default(), old.path(), new.path()).unwrap();
        moved.finish();

        assert!(late.is_file(), "the clip saved during the move was deleted");
        assert_eq!(fs::read(&late).unwrap(), b"new clip");
        assert_rows_match_files(&library, 4);
    }

    #[test]
    fn recorder_temp_files_are_not_moved() {
        let old = tempfile::tempdir().unwrap();
        let new = tempfile::tempdir().unwrap();
        clip_file(old.path(), "Hades", "Hades 1.mp4");
        let temp = clip_file(old.path(), "Hades", ".overworld-clip-1-0.tmp.mp4");
        let library = Library::open_in_memory().unwrap();
        move_game_folders(
            &LibraryMoves(&library),
            &MoveJournal::default(),
            old.path(),
            new.path(),
        )
        .unwrap()
        .finish();
        assert!(temp.is_file());
        assert!(new.path().join("Hades").join("Hades 1.mp4").is_file());
    }

    #[test]
    fn journal_resolves_moved_files_for_the_save_flow() {
        let old = tempfile::tempdir().unwrap();
        let new = tempfile::tempdir().unwrap();
        // Saved to disk but not yet in the library when the move runs.
        let saved = clip_file(old.path(), "Hades", "Hades 1.mp4");
        let library = Library::open_in_memory().unwrap();
        let journal = MoveJournal::default();
        move_game_folders(&LibraryMoves(&library), &journal, old.path(), new.path())
            .unwrap()
            .finish();
        let now = journal.with_current_path(&saved, Path::to_path_buf);
        assert_eq!(now, new.path().join("Hades").join("Hades 1.mp4"));
        assert!(now.is_file());
        let untouched = old.path().join("Other").join("x.mp4");
        assert_eq!(
            journal.with_current_path(&untouched, Path::to_path_buf),
            untouched
        );
    }

    #[test]
    fn path_comparison_ignores_case() {
        assert!(same_path(Path::new(r"C:\Clips"), Path::new(r"c:\clips")));
        assert!(is_within(
            Path::new(r"C:\Clips\Hades"),
            Path::new(r"C:\clips")
        ));
        assert!(!is_within(
            Path::new(r"C:\ClipsOld"),
            Path::new(r"C:\Clips")
        ));
    }
}
