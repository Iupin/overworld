use super::*;
use crate::library::NewClip;
use crate::types::ClipTrack;
use std::cell::{Cell, RefCell};

const NAMES: [(&str, &str); 4] = [
    ("Lantern Deep", "Lantern Deep 1.mp4"),
    ("Lantern Deep", "Lantern Deep 2.mp4"),
    ("东方", "东方 1.mp4"),
    ("东方", "东方 2.mp4"),
];

fn clip_file(dir: &Path, folder: &str, name: &str) -> PathBuf {
    let folder = dir.join(folder);
    fs::create_dir_all(&folder).unwrap();
    let path = folder.join(name);
    fs::write(&path, b"mp4").unwrap();
    path
}

/// Two games with two clips each, all in the library with a track and a tag.
fn library_with_clips(old: &Path) -> Library {
    let library = Library::open_in_memory().unwrap();
    for (i, (folder, name)) in NAMES.iter().enumerate() {
        let path = clip_file(old, folder, name);
        let clip = library
            .add_clip(NewClip {
                name: name.trim_end_matches(".mp4").into(),
                path,
                game_id: format!("game:{folder}"),
                game_name: folder.to_string(),
                created_at: i as i64,
                duration_ms: 1000,
                size_bytes: 3,
                thumbnail_path: None,
                tracks: vec![ClipTrack {
                    index: 1,
                    label: "Game".into(),
                    in_mix: true,
                }],
            })
            .unwrap();
        library.set_tags(clip.id, &[format!("tag{i}")]).unwrap();
    }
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

fn pending_in(dir: &Path) -> PendingRepoints {
    PendingRepoints::new(
        dir.join("pending-repoints.json"),
        dir.join("move-in-progress.json"),
    )
}

/// What a [`Faulty`] has seen so far.
#[derive(Default)]
struct Log {
    /// Sources of forward moves (old folder -> new folder), first attempt order.
    forward: Vec<PathBuf>,
    /// Every move attempted, before the current one.
    moves: Vec<(PathBuf, PathBuf)>,
}

impl Log {
    fn attempts(&self, from: &Path, to: &Path) -> usize {
        self.moves
            .iter()
            .filter(|(f, t)| f == from && t == to)
            .count()
    }
}

type Rule<'a> = Box<dyn Fn(&Log, &Path, &Path) -> bool + 'a>;

/// [`LibraryMoves`] with failures injected by rules over what happened so far. `lift()`
/// turns all failures off.
struct Faulty<'a> {
    real: LibraryMoves<'a>,
    old: PathBuf,
    log: RefCell<Log>,
    lifted: Cell<bool>,
    fail_move: Rule<'a>,
    fail_repoint: Rule<'a>,
    /// Copies the file and reports it as in both places.
    duplicate: Rule<'a>,
    before_move: Box<dyn Fn(&Path) + 'a>,
    /// Moves as across drives: copy, then delete (never a rename).
    copy_only: bool,
}

impl<'a> Faulty<'a> {
    fn new(library: &'a Library, old: &Path) -> Self {
        Faulty {
            real: LibraryMoves(library),
            old: old.to_path_buf(),
            log: RefCell::new(Log::default()),
            lifted: Cell::new(false),
            fail_move: Box::new(|_, _, _| false),
            fail_repoint: Box::new(|_, _, _| false),
            duplicate: Box::new(|_, _, _| false),
            before_move: Box::new(|_| {}),
            copy_only: false,
        }
    }

    fn lift(&self) {
        self.lifted.set(true);
    }
}

impl MoveOps for Faulty<'_> {
    fn move_file(&self, from: &Path, to: &Path) -> std::result::Result<(), MoveFileError> {
        (self.before_move)(from);
        let (fail, duplicate) = {
            let mut log = self.log.borrow_mut();
            if from.starts_with(&self.old)
                && !to.starts_with(&self.old)
                && !log.forward.iter().any(|f| f == from)
            {
                log.forward.push(from.to_path_buf());
            }
            let fail = !self.lifted.get() && (self.fail_move)(&log, from, to);
            let duplicate = !self.lifted.get() && (self.duplicate)(&log, from, to);
            log.moves.push((from.to_path_buf(), to.to_path_buf()));
            (fail, duplicate)
        };
        if duplicate {
            fs::copy(from, to).unwrap();
            return Err(MoveFileError::Duplicated(AppError::Io(
                std::io::Error::other(format!("injected: cannot delete {}", from.display())),
            )));
        }
        if fail {
            return Err(MoveFileError::Unchanged(AppError::Io(
                std::io::Error::other(format!("injected: cannot move {}", from.display())),
            )));
        }
        if self.copy_only {
            return copy_then_delete(from, to);
        }
        self.real.move_file(from, to)
    }

    fn repoint(&self, from: &Path, to: &Path) -> Result<()> {
        if !self.lifted.get() && (self.fail_repoint)(&self.log.borrow(), from, to) {
            return Err(AppError::Io(std::io::Error::other(format!(
                "injected: cannot repoint {}",
                from.display()
            ))));
        }
        self.real.repoint(from, to)
    }

    fn rows(&self) -> Result<Vec<PathBuf>> {
        self.real.rows()
    }
}

fn is_forward(old: &Path, from: &Path, to: &Path) -> bool {
    from.starts_with(old) && !to.starts_with(old)
}

fn row_at(library: &Library, path: &Path) -> Option<crate::types::Clip> {
    library
        .list_clips()
        .unwrap()
        .into_iter()
        .find(|c| c.path == path)
}

fn no_probe(_: &Path) -> Option<i64> {
    Some(1000)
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
        &pending_in(old.path()),
        old.path(),
        new.path(),
    )
    .unwrap();
    moved.finish();

    assert!(new.path().join("Lantern Deep").join("Lantern Deep 1.mp4").is_file());
    assert!(new.path().join("东方").join("东方 2.mp4").is_file());
    assert!(!old.path().join("Lantern Deep").exists(), "emptied folder removed");
    assert!(!old.path().join("东方").exists());
    assert!(old.path().join("Unrelated").join("notes.txt").is_file());
    assert_rows_match_files(&library, 4);
    for clip in library.list_clips().unwrap() {
        assert!(clip.path.starts_with(new.path()), "{:?}", clip.path);
        assert_eq!(clip.tracks.len(), 1);
    }
}

#[test]
fn merges_into_an_existing_game_folder_but_never_overwrites() {
    let old = tempfile::tempdir().unwrap();
    let new = tempfile::tempdir().unwrap();
    clip_file(old.path(), "Lantern Deep", "Lantern Deep 1.mp4");
    clip_file(new.path(), "Lantern Deep", "Lantern Deep 2.mp4");
    let library = Library::open_in_memory().unwrap();
    let journal = MoveJournal::default();
    let pending = pending_in(old.path());
    move_game_folders(
        &LibraryMoves(&library),
        &journal,
        &pending,
        old.path(),
        new.path(),
    )
    .unwrap()
    .finish();
    assert!(new.path().join("Lantern Deep").join("Lantern Deep 1.mp4").is_file());
    assert!(new.path().join("Lantern Deep").join("Lantern Deep 2.mp4").is_file());

    let old = tempfile::tempdir().unwrap();
    let original = clip_file(old.path(), "Lantern Deep", "Lantern Deep 2.mp4");
    let err = move_game_folders(
        &LibraryMoves(&library),
        &journal,
        &pending,
        old.path(),
        new.path(),
    )
    .unwrap_err();
    assert!(
        matches!(err, MoveError::Unchanged(AppError::InvalidInput(_), _)),
        "{err:?}"
    );
    assert!(original.is_file(), "nothing moved on a collision");
}

#[test]
fn move_into_own_subfolder_is_rejected() {
    let old = tempfile::tempdir().unwrap();
    clip_file(old.path(), "Lantern Deep", "Lantern Deep 1.mp4");
    let library = Library::open_in_memory().unwrap();
    let inner = old.path().join("Sub");
    assert!(matches!(
        move_game_folders(
            &LibraryMoves(&library),
            &MoveJournal::default(),
            &pending_in(old.path()),
            old.path(),
            &inner
        ),
        Err(MoveError::Unchanged(AppError::InvalidInput(_), _))
    ));
}

#[test]
fn a_move_failing_partway_is_rolled_back_completely() {
    let old = tempfile::tempdir().unwrap();
    let new = tempfile::tempdir().unwrap();
    let library = library_with_clips(old.path());
    let before = library.list_clips().unwrap();
    let mut ops = Faulty::new(&library, old.path());
    let o = old.path().to_path_buf();
    // The third file's forward move fails.
    ops.fail_move = Box::new(move |log, from, to| {
        is_forward(&o, from, to) && log.forward.len() == 3 && log.forward[2] == from
    });

    let err = move_game_folders(
        &ops,
        &MoveJournal::default(),
        &pending_in(old.path()),
        old.path(),
        new.path(),
    )
    .unwrap_err();

    assert!(matches!(err, MoveError::Unchanged(_, _)), "{err:?}");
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
    let mut ops = Faulty::new(&library, old.path());
    let o = old.path().to_path_buf();
    // Every try to repoint the second file forward fails.
    ops.fail_repoint = Box::new(move |log, from, to| {
        is_forward(&o, from, to) && log.forward.get(1).is_some_and(|f| f == from)
    });

    let err = move_game_folders(
        &ops,
        &MoveJournal::default(),
        &pending_in(old.path()),
        old.path(),
        new.path(),
    )
    .unwrap_err();

    assert!(matches!(err, MoveError::Unchanged(_, _)), "{err:?}");
    assert_eq!(library.list_clips().unwrap(), before);
    assert_eq!(files_under(old.path()), 4);
    assert_eq!(files_under(new.path()), 0);
}

#[test]
fn a_repoint_failing_once_is_retried() {
    let old = tempfile::tempdir().unwrap();
    let new = tempfile::tempdir().unwrap();
    let library = library_with_clips(old.path());
    let mut ops = Faulty::new(&library, old.path());
    let failed = Cell::new(false);
    ops.fail_repoint = Box::new(move |_, _, _| !failed.replace(true));
    move_game_folders(
        &ops,
        &MoveJournal::default(),
        &pending_in(old.path()),
        old.path(),
        new.path(),
    )
    .unwrap()
    .finish();
    assert_rows_match_files(&library, 4);
    assert_eq!(files_under(new.path()), 4);
}

#[test]
fn a_failed_rollback_leaves_a_split_with_every_row_on_its_file() {
    let old = tempfile::tempdir().unwrap();
    let new = tempfile::tempdir().unwrap();
    let library = library_with_clips(old.path());
    let mut ops = Faulty::new(&library, old.path());
    let o = old.path().to_path_buf();
    // The third forward move fails; moving the first file back fails every time.
    ops.fail_move = Box::new(move |log, from, to| {
        (is_forward(&o, from, to) && log.forward.len() == 3 && log.forward[2] == from)
            || (to.starts_with(&o) && log.forward.first().is_some_and(|f| f == to))
    });

    let err = move_game_folders(
        &ops,
        &MoveJournal::default(),
        &pending_in(old.path()),
        old.path(),
        new.path(),
    )
    .unwrap_err();

    assert!(
        matches!(err, MoveError::Split(_, Leftovers { unmatched: 0, .. })),
        "{err:?}"
    );
    assert_rows_match_files(&library, 4);
    assert_eq!(files_under(old.path()), 3);
    assert_eq!(files_under(new.path()), 1);
}

#[test]
fn a_repoint_failing_during_undo_leaves_the_file_moved_with_its_row() {
    let old = tempfile::tempdir().unwrap();
    let new = tempfile::tempdir().unwrap();
    let library = library_with_clips(old.path());
    let mut ops = Faulty::new(&library, old.path());
    let (o1, o2) = (old.path().to_path_buf(), old.path().to_path_buf());
    ops.fail_move = Box::new(move |log, from, to| {
        is_forward(&o1, from, to) && log.forward.len() == 3 && log.forward[2] == from
    });
    // Pointing the second file's row back at the old folder fails every time.
    ops.fail_repoint = Box::new(move |log, _from, to| {
        to.starts_with(&o2) && log.forward.get(1).is_some_and(|f| f == to)
    });

    let err = move_game_folders(
        &ops,
        &MoveJournal::default(),
        &pending_in(old.path()),
        old.path(),
        new.path(),
    )
    .unwrap_err();

    // The file was moved forward again, so its row (still on the new path) is right.
    assert!(
        matches!(
            err,
            MoveError::Split(
                _,
                Leftovers {
                    left: 1,
                    unmatched: 0,
                    ..
                }
            )
        ),
        "{err:?}"
    );
    assert_rows_match_files(&library, 4);
    assert_eq!(files_under(new.path()), 1);
}

#[test]
fn stuck_forward_is_recorded_kept_through_rescans_and_repaired() {
    let old = tempfile::tempdir().unwrap();
    let new = tempfile::tempdir().unwrap();
    let data = tempfile::tempdir().unwrap();
    let library = library_with_clips(old.path());
    let pending = pending_in(data.path());
    let mut ops = Faulty::new(&library, old.path());
    let (o1, o2) = (old.path().to_path_buf(), old.path().to_path_buf());
    // The second file: its repoint forward fails, and so does moving it back.
    ops.fail_repoint = Box::new(move |log, from, _to| {
        from.starts_with(&o1) && log.forward.get(1).is_some_and(|f| f == from)
    });
    ops.fail_move = Box::new(move |log, _from, to| {
        to.starts_with(&o2) && log.forward.get(1).is_some_and(|f| f == to)
    });

    let err = move_game_folders(
        &ops,
        &MoveJournal::default(),
        &pending,
        old.path(),
        new.path(),
    )
    .unwrap_err();
    assert!(
        matches!(err, MoveError::Split(_, Leftovers { unmatched: 1, .. })),
        "{err:?}"
    );

    let stuck_row = ops.log.borrow().forward[1].clone();
    let stuck_file = new.path().join(stuck_row.strip_prefix(old.path()).unwrap());
    assert!(stuck_file.is_file());
    assert!(!stuck_row.exists());
    assert_eq!(
        pending.entries().unwrap(),
        vec![PendingRepoint {
            file: stuck_file.clone(),
            row: stuck_row.clone(),
            stray_copy: false
        }]
    );
    let before = row_at(&library, &stuck_row).expect("row kept");

    // With the failure still there, rescans of either folder neither drop the row nor add
    // the file as a new clip.
    for dir in [new.path(), old.path()] {
        assert!(rescan_with_repairs(&library, &pending, &ops, dir, no_probe).is_err());
        assert_eq!(library.list_clips().unwrap().len(), 4);
        assert!(row_at(&library, &stuck_row).is_some());
        assert!(row_at(&library, &stuck_file).is_none());
    }

    ops.lift();
    rescan_with_repairs(&library, &pending, &ops, new.path(), no_probe).unwrap();
    let repaired = row_at(&library, &stuck_file).expect("row repaired");
    assert_eq!(repaired.id, before.id);
    assert_eq!(repaired.name, before.name);
    assert_eq!(repaired.tags, before.tags);
    assert_eq!(repaired.tracks, before.tracks);
    assert!(pending.entries().unwrap().is_empty());
    assert_rows_match_files(&library, 4);
}

#[test]
fn stuck_during_undo_is_recorded_and_repaired() {
    let old = tempfile::tempdir().unwrap();
    let new = tempfile::tempdir().unwrap();
    let data = tempfile::tempdir().unwrap();
    let library = library_with_clips(old.path());
    let pending = pending_in(data.path());
    let mut ops = Faulty::new(&library, old.path());
    let (o1, o2) = (old.path().to_path_buf(), old.path().to_path_buf());
    // The third forward move fails. Undoing the second file: it moves back, but pointing
    // its row back fails, and so does moving it forward again.
    ops.fail_move = Box::new(move |log, from, to| {
        if !is_forward(&o1, from, to) {
            return false;
        }
        (log.forward.len() == 3 && log.forward[2] == from)
            || (log.forward.get(1).is_some_and(|f| f == from) && log.attempts(from, to) >= 1)
    });
    ops.fail_repoint = Box::new(move |log, _from, to| {
        to.starts_with(&o2) && log.forward.get(1).is_some_and(|f| f == to)
    });

    let err = move_game_folders(
        &ops,
        &MoveJournal::default(),
        &pending,
        old.path(),
        new.path(),
    )
    .unwrap_err();
    assert!(
        matches!(err, MoveError::Split(_, Leftovers { unmatched: 1, .. })),
        "{err:?}"
    );

    let file_at = ops.log.borrow().forward[1].clone(); // back in the old folder
    let row_on = new.path().join(file_at.strip_prefix(old.path()).unwrap());
    assert!(file_at.is_file());
    assert_eq!(
        pending.entries().unwrap(),
        vec![PendingRepoint {
            file: file_at.clone(),
            row: row_on.clone(),
            stray_copy: false
        }]
    );
    let before = row_at(&library, &row_on).expect("row kept");
    for dir in [new.path(), old.path()] {
        assert!(rescan_with_repairs(&library, &pending, &ops, dir, no_probe).is_err());
        assert_eq!(library.list_clips().unwrap().len(), 4);
    }

    ops.lift();
    rescan_with_repairs(&library, &pending, &ops, old.path(), no_probe).unwrap();
    let repaired = row_at(&library, &file_at).expect("row repaired");
    assert_eq!(repaired.id, before.id);
    assert_eq!(repaired.tags, before.tags);
    assert_eq!(repaired.tracks, before.tracks);
    assert!(pending.entries().unwrap().is_empty());
    assert_rows_match_files(&library, 4);
}

#[test]
fn undo_after_success_puts_everything_back() {
    let old = tempfile::tempdir().unwrap();
    let new = tempfile::tempdir().unwrap();
    let library = library_with_clips(old.path());
    let before = library.list_clips().unwrap();
    let ops = LibraryMoves(&library);
    let journal = MoveJournal::default();
    let pending = pending_in(old.path());
    let moved = move_game_folders(&ops, &journal, &pending, old.path(), new.path()).unwrap();
    assert!(moved.undo(&ops, &journal, &pending).is_clean());
    assert_eq!(library.list_clips().unwrap(), before);
    assert_eq!(files_under(old.path()), 4);
    assert!(
        !new.path().join("Lantern Deep").exists(),
        "created folders removed"
    );
}

#[test]
fn a_clip_saved_into_the_source_during_the_move_survives() {
    let old = tempfile::tempdir().unwrap();
    let new = tempfile::tempdir().unwrap();
    let library = library_with_clips(old.path());
    let late = old.path().join("Lantern Deep").join("Lantern Deep 3.mp4");
    let mut ops = Faulty::new(&library, old.path());
    let late_clip = late.clone();
    let moves = Cell::new(0);
    // A save finishing after the folder was listed, while files are moving.
    ops.before_move = Box::new(move |_| {
        moves.set(moves.get() + 1);
        if moves.get() == 2 {
            fs::write(&late_clip, b"new clip").unwrap();
        }
    });

    let moved = move_game_folders(
        &ops,
        &MoveJournal::default(),
        &pending_in(old.path()),
        old.path(),
        new.path(),
    )
    .unwrap();
    moved.finish();

    assert!(late.is_file(), "the clip saved during the move was deleted");
    assert_eq!(fs::read(&late).unwrap(), b"new clip");
    assert_rows_match_files(&library, 4);
}

#[test]
fn screenshots_move_with_their_game_folders_also_without_clips() {
    let old = tempfile::tempdir().unwrap();
    let new = tempfile::tempdir().unwrap();
    let library = library_with_clips(old.path());
    let with_clips = clip_file(old.path(), "Lantern Deep\\Screenshots", "Lantern Deep 2026-12-14 20-01-02.png");
    // A game with screenshots and no clips yet, and desktop capture's folder.
    let only_shots = clip_file(old.path(), "Skyward Peak\\Screenshots", "Skyward Peak 2026-12-14 20-01-03.png");
    clip_file(old.path(), "Desktop\\Screenshots", "Desktop 2026-12-14 20-01-04.png");
    // A folder that only has an empty Screenshots folder, and one of other files, stay.
    fs::create_dir_all(old.path().join("Empty").join("Screenshots")).unwrap();
    clip_file(old.path(), "Unrelated\\Screenshots", "notes.txt");
    fs::remove_file(old.path().join("Unrelated").join("Screenshots").join("notes.txt")).unwrap();
    fs::write(old.path().join("Unrelated").join("notes.txt"), b"x").unwrap();

    move_game_folders(
        &LibraryMoves(&library),
        &MoveJournal::default(),
        &pending_in(old.path()),
        old.path(),
        new.path(),
    )
    .unwrap()
    .finish();

    let moved = |game: &str, name: &str| new.path().join(game).join("Screenshots").join(name);
    assert!(moved("Lantern Deep", "Lantern Deep 2026-12-14 20-01-02.png").is_file());
    assert!(moved("Skyward Peak", "Skyward Peak 2026-12-14 20-01-03.png").is_file());
    assert!(moved("Desktop", "Desktop 2026-12-14 20-01-04.png").is_file());
    assert!(!with_clips.exists() && !only_shots.exists());
    assert!(!old.path().join("Skyward Peak").exists(), "emptied folder removed");
    assert!(old.path().join("Unrelated").join("notes.txt").is_file());
    assert!(old.path().join("Empty").join("Screenshots").is_dir());
    assert!(!new.path().join("Empty").exists() && !new.path().join("Unrelated").exists());
    // Screenshots are not library items.
    assert_rows_match_files(&library, 4);
}

#[test]
fn recorder_temp_files_are_not_moved() {
    let old = tempfile::tempdir().unwrap();
    let new = tempfile::tempdir().unwrap();
    clip_file(old.path(), "Lantern Deep", "Lantern Deep 1.mp4");
    let temp = clip_file(old.path(), "Lantern Deep", ".overworld-clip-1-0.tmp.mp4");
    let library = Library::open_in_memory().unwrap();
    move_game_folders(
        &LibraryMoves(&library),
        &MoveJournal::default(),
        &pending_in(old.path()),
        old.path(),
        new.path(),
    )
    .unwrap()
    .finish();
    assert!(temp.is_file());
    assert!(new.path().join("Lantern Deep").join("Lantern Deep 1.mp4").is_file());
}

// ---- journal ----

#[test]
fn journal_resolves_moved_files_for_the_save_flow() {
    let old = tempfile::tempdir().unwrap();
    let new = tempfile::tempdir().unwrap();
    // Saved to disk but not yet in the library when the move runs.
    let saved = clip_file(old.path(), "Lantern Deep", "Lantern Deep 1.mp4");
    let library = Library::open_in_memory().unwrap();
    let journal = MoveJournal::default();
    move_game_folders(
        &LibraryMoves(&library),
        &journal,
        &pending_in(old.path()),
        old.path(),
        new.path(),
    )
    .unwrap()
    .finish();
    let now = journal.with_current_path(&saved, Path::to_path_buf);
    assert_eq!(now, new.path().join("Lantern Deep").join("Lantern Deep 1.mp4"));
    assert!(now.is_file());
    let untouched = old.path().join("Other").join("x.mp4");
    assert_eq!(
        journal.with_current_path(&untouched, Path::to_path_buf),
        untouched
    );
}

#[test]
fn journal_follows_a_file_moved_twice_and_clears_after_running_saves() {
    let journal = MoveJournal::default();
    let (a, b, c) = (
        PathBuf::from(r"C:\A\x.mp4"),
        PathBuf::from(r"D:\B\x.mp4"),
        PathBuf::from(r"E:\C\x.mp4"),
    );
    {
        let mut j = journal.lock();
        j.moved.insert(key(&a), b.clone());
        j.moved.insert(key(&b), c.clone());
    }
    assert_eq!(journal.with_current_path(&a, Path::to_path_buf), c);

    let save = journal.track_save();
    journal.clear();
    assert_eq!(
        journal.with_current_path(&a, Path::to_path_buf),
        c,
        "kept while a save runs"
    );
    drop(save);
    assert_eq!(
        journal.with_current_path(&a, Path::to_path_buf),
        a,
        "cleared when it ends"
    );
}

// ---- pending repoints ----

#[test]
fn pending_file_missing_or_corrupt_counts_as_empty_and_corrupt_is_kept_aside() {
    let data = tempfile::tempdir().unwrap();
    let pending = pending_in(data.path());
    assert!(pending.entries().unwrap().is_empty());

    fs::write(data.path().join("pending-repoints.json"), b"{ not json").unwrap();
    assert!(pending.entries().unwrap().is_empty());
    let aside: Vec<_> = fs::read_dir(data.path())
        .unwrap()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().contains(".bad-"))
        .collect();
    assert_eq!(aside.len(), 1, "corrupt file renamed aside, not deleted");
    assert_eq!(fs::read(aside[0].path()).unwrap(), b"{ not json");

    let entry = PendingRepoint {
        file: data.path().join("a.mp4"),
        row: data.path().join("b.mp4"),
        stray_copy: false,
    };
    pending.add(entry.clone()).unwrap();
    assert_eq!(pending_in(data.path()).entries().unwrap(), vec![entry]);
    assert!(!data.path().join("pending-repoints.json.tmp").exists());
}

#[test]
fn stray_copy_is_removed_while_its_original_exists() {
    let data = tempfile::tempdir().unwrap();
    let original = clip_file(data.path(), "Old", "x.mp4");
    let copy = clip_file(data.path(), "New", "x.mp4");
    let library = Library::open_in_memory().unwrap();
    let pending = pending_in(data.path());
    pending
        .add(PendingRepoint {
            file: copy.clone(),
            row: original.clone(),
            stray_copy: true,
        })
        .unwrap();
    assert_eq!(pending.apply(&LibraryMoves(&library)).unwrap(), 0);
    assert!(!copy.exists());
    assert!(original.is_file());
    assert!(pending.entries().unwrap().is_empty());
    assert!(!data.path().join("pending-repoints.json").exists());
}

#[test]
fn pending_entry_whose_file_is_gone_is_dropped() {
    let data = tempfile::tempdir().unwrap();
    let library = Library::open_in_memory().unwrap();
    let pending = pending_in(data.path());
    pending
        .add(PendingRepoint {
            file: data.path().join("gone.mp4"),
            row: data.path().join("row.mp4"),
            stray_copy: false,
        })
        .unwrap();
    assert_eq!(pending.apply(&LibraryMoves(&library)).unwrap(), 0);
    assert!(pending.entries().unwrap().is_empty());
}

// ---- switching ----

/// Runs [`switch_clips_dir`] with recording fakes for commit and rescan.
struct Harness {
    commits: RefCell<Vec<PathBuf>>,
    rescans: RefCell<Vec<PathBuf>>,
    commit_fails: bool,
}

impl Harness {
    fn new(commit_fails: bool) -> Self {
        Harness {
            commits: RefCell::new(Vec::new()),
            rescans: RefCell::new(Vec::new()),
            commit_fails,
        }
    }

    fn run(
        &self,
        ops: &impl MoveOps,
        journal: &MoveJournal,
        pending: &PendingRepoints,
        old: &Path,
        new: &Path,
        move_files: bool,
    ) -> Result<Settings> {
        let mut commit = |dir: &Path| -> Result<Settings> {
            self.commits.borrow_mut().push(dir.to_path_buf());
            if self.commit_fails {
                return Err(AppError::Io(std::io::Error::other("disk full")));
            }
            Ok(Settings {
                clips_dir: Some(dir.to_path_buf()),
                ..Settings::default()
            })
        };
        let mut rescan = |dir: &Path| -> Result<bool> {
            self.rescans.borrow_mut().push(dir.to_path_buf());
            Ok(false)
        };
        switch_clips_dir(
            SwitchDeps {
                ops,
                journal,
                pending,
                commit: &mut commit,
                rescan: &mut rescan,
            },
            Some(old),
            new,
            move_files,
        )
    }
}

#[test]
fn switch_success_commits_the_new_folder_and_rescans_it() {
    let old = tempfile::tempdir().unwrap();
    let new = tempfile::tempdir().unwrap();
    let library = library_with_clips(old.path());
    let journal = MoveJournal::default();
    let h = Harness::new(false);
    let saved = h
        .run(
            &LibraryMoves(&library),
            &journal,
            &pending_in(old.path()),
            old.path(),
            new.path(),
            true,
        )
        .unwrap();
    assert_eq!(saved.clips_dir.as_deref(), Some(new.path()));
    assert_eq!(*h.commits.borrow(), vec![new.path().to_path_buf()]);
    assert_eq!(*h.rescans.borrow(), vec![new.path().to_path_buf()]);
    assert!(!old.path().join("Lantern Deep").exists());
    assert!(
        journal.lock().moved.is_empty(),
        "journal cleared at the end"
    );
    assert_rows_match_files(&library, 4);
}

#[test]
fn switch_without_moving_commits_and_rescans() {
    let old = tempfile::tempdir().unwrap();
    let new = tempfile::tempdir().unwrap();
    let library = library_with_clips(old.path());
    let h = Harness::new(false);
    h.run(
        &LibraryMoves(&library),
        &MoveJournal::default(),
        &pending_in(old.path()),
        old.path(),
        new.path(),
        false,
    )
    .unwrap();
    assert_eq!(*h.commits.borrow(), vec![new.path().to_path_buf()]);
    assert_eq!(*h.rescans.borrow(), vec![new.path().to_path_buf()]);
    assert_eq!(files_under(old.path()), 4, "nothing moved");
}

#[test]
fn switch_after_a_split_commits_the_new_folder_without_rescanning() {
    let old = tempfile::tempdir().unwrap();
    let new = tempfile::tempdir().unwrap();
    let data = tempfile::tempdir().unwrap();
    let library = library_with_clips(old.path());
    let mut ops = Faulty::new(&library, old.path());
    let (o1, o2) = (old.path().to_path_buf(), old.path().to_path_buf());
    ops.fail_repoint = Box::new(move |log, from, _| {
        from.starts_with(&o1) && log.forward.get(1).is_some_and(|f| f == from)
    });
    ops.fail_move = Box::new(move |log, _, to| {
        to.starts_with(&o2) && log.forward.get(1).is_some_and(|f| f == to)
    });
    let journal = MoveJournal::default();
    let h = Harness::new(false);

    let err = h
        .run(
            &ops,
            &journal,
            &pending_in(data.path()),
            old.path(),
            new.path(),
            true,
        )
        .unwrap_err()
        .to_string();

    assert_eq!(*h.commits.borrow(), vec![new.path().to_path_buf()]);
    assert!(h.rescans.borrow().is_empty(), "no rescan after a split");
    assert!(err.contains(&old.path().display().to_string()), "{err}");
    assert!(
        err.contains(&format!("now {}", new.path().display())),
        "{err}"
    );
    assert!(err.contains("1 clips could not be matched"), "{err}");
    assert!(!err.contains("Every clip is still in the library"), "{err}");
    assert!(journal.lock().moved.is_empty());
    assert_eq!(library.list_clips().unwrap().len(), 4);
}

#[test]
fn switch_whose_settings_save_fails_undoes_the_move() {
    let old = tempfile::tempdir().unwrap();
    let new = tempfile::tempdir().unwrap();
    let library = library_with_clips(old.path());
    let before = library.list_clips().unwrap();
    let h = Harness::new(true);
    let err = h
        .run(
            &LibraryMoves(&library),
            &MoveJournal::default(),
            &pending_in(old.path()),
            old.path(),
            new.path(),
            true,
        )
        .unwrap_err();
    assert!(err.to_string().contains("disk full"), "{err}");
    assert!(h.rescans.borrow().is_empty());
    assert_eq!(library.list_clips().unwrap(), before);
    assert_eq!(files_under(old.path()), 4);
    assert_eq!(files_under(new.path()), 0);
}

#[test]
fn path_comparison_ignores_case() {
    assert!(same_path(Path::new(r"C:\Clips"), Path::new(r"c:\clips")));
    assert!(is_within(
        Path::new(r"C:\Clips\Lantern Deep"),
        Path::new(r"C:\clips")
    ));
    assert!(!is_within(
        Path::new(r"C:\ClipsOld"),
        Path::new(r"C:\Clips")
    ));
}

// ---- round 3 ----

/// Makes the second clip moved forward stuck: its repoint and every move back fail.
fn make_second_stuck(ops: &mut Faulty<'_>, old: &Path) {
    let (o1, o2) = (old.to_path_buf(), old.to_path_buf());
    ops.fail_repoint = Box::new(move |log, from, _| {
        from.starts_with(&o1) && log.forward.get(1).is_some_and(|f| f == from)
    });
    ops.fail_move = Box::new(move |log, _, to| {
        to.starts_with(&o2) && log.forward.get(1).is_some_and(|f| f == to)
    });
}

#[test]
fn switching_again_while_a_clip_is_stuck_is_refused() {
    let old = tempfile::tempdir().unwrap();
    let new = tempfile::tempdir().unwrap();
    let other = tempfile::tempdir().unwrap();
    let data = tempfile::tempdir().unwrap();
    let library = library_with_clips(old.path());
    let pending = pending_in(data.path());
    let mut ops = Faulty::new(&library, old.path());
    make_second_stuck(&mut ops, old.path());
    let journal = MoveJournal::default();
    Harness::new(false)
        .run(&ops, &journal, &pending, old.path(), new.path(), true)
        .unwrap_err();
    let before_new = files_under(new.path());

    for move_files in [true, false] {
        let h = Harness::new(false);
        let err = h
            .run(
                &ops,
                &journal,
                &pending,
                new.path(),
                other.path(),
                move_files,
            )
            .unwrap_err()
            .to_string();
        assert!(err.contains("cannot be changed yet"), "{err}");
        assert!(err.contains("Try again after a rescan"), "{err}");
        let stuck_row = ops.log.borrow().forward[1].clone();
        let stuck_file = new.path().join(stuck_row.strip_prefix(old.path()).unwrap());
        assert!(err.contains(&stuck_file.display().to_string()), "{err}");
        assert!(
            err.contains("waiting to be matched to its library entry"),
            "{err}"
        );
        assert!(h.commits.borrow().is_empty(), "nothing committed");
        assert!(h.rescans.borrow().is_empty());
    }
    assert_eq!(files_under(new.path()), before_new, "nothing moved");
    assert_eq!(files_under(other.path()), 0);
    assert_eq!(pending.entries().unwrap().len(), 1, "the entry is kept");

    // Once the repair goes through, switching works again, and the stuck clip's row
    // follows its file with its tags.
    let stuck_row = ops.log.borrow().forward[1].clone();
    let tags = row_at(&library, &stuck_row).unwrap().tags;
    ops.lift();
    Harness::new(false)
        .run(&ops, &journal, &pending, new.path(), other.path(), true)
        .unwrap();
    assert_rows_match_files(&library, 4);
    let relative = stuck_row.strip_prefix(old.path()).unwrap();
    let moved = row_at(&library, &other.path().join(relative)).expect("row followed");
    assert_eq!(moved.tags, tags);
}

#[test]
fn a_pending_file_that_cannot_be_read_postpones_rescans_and_switches() {
    let old = tempfile::tempdir().unwrap();
    let new = tempfile::tempdir().unwrap();
    let data = tempfile::tempdir().unwrap();
    let library = library_with_clips(old.path());
    // A folder where the file should be: reading it fails with an error other than
    // "not found".
    fs::create_dir(data.path().join("pending-repoints.json")).unwrap();
    let pending = pending_in(data.path());
    let ops = LibraryMoves(&library);

    assert!(pending.entries().is_err());
    assert!(pending.apply(&ops).is_err());
    assert!(rescan_with_repairs(&library, &pending, &ops, old.path(), no_probe).is_err());
    let h = Harness::new(false);
    assert!(h
        .run(
            &ops,
            &MoveJournal::default(),
            &pending,
            old.path(),
            new.path(),
            true
        )
        .is_err());
    assert!(h.commits.borrow().is_empty());
    assert!(
        data.path().join("pending-repoints.json").is_dir(),
        "not set aside"
    );
    assert_eq!(files_under(old.path()), 4);
}

#[test]
fn a_crash_mid_move_is_reconciled_by_the_startup_repair() {
    let old = tempfile::tempdir().unwrap();
    let new = tempfile::tempdir().unwrap();
    let data = tempfile::tempdir().unwrap();
    let library = library_with_clips(old.path());
    let pending = pending_in(data.path());
    let row = old.path().join("Lantern Deep").join("Lantern Deep 1.mp4");
    let before = row_at(&library, &row).unwrap();
    // The app died after this file moved and before its repoint committed.
    pending.begin_move(old.path(), new.path()).unwrap();
    let moved_to = new.path().join("Lantern Deep").join("Lantern Deep 1.mp4");
    fs::create_dir_all(moved_to.parent().unwrap()).unwrap();
    fs::rename(&row, &moved_to).unwrap();

    // The startup step.
    pending
        .repair(&LibraryMoves(&library), Some(old.path()))
        .unwrap();

    let after = row_at(&library, &moved_to).expect("row follows the moved file");
    assert_eq!(after.id, before.id);
    assert_eq!(after.name, before.name);
    assert_eq!(after.tags, before.tags);
    assert_eq!(after.tracks, before.tracks);
    assert!(!pending.move_marked(), "marker removed");
    assert!(!library.rescan(old.path(), no_probe).unwrap());
    assert_eq!(
        library.list_clips().unwrap().len(),
        4,
        "the rescan deleted nothing"
    );
}

#[test]
fn a_crash_mid_undo_is_reconciled_back() {
    let old = tempfile::tempdir().unwrap();
    let new = tempfile::tempdir().unwrap();
    let data = tempfile::tempdir().unwrap();
    let library = library_with_clips(old.path());
    let pending = pending_in(data.path());
    let ops = LibraryMoves(&library);
    pending.begin_move(old.path(), new.path()).unwrap();
    move_game_folders(
        &ops,
        &MoveJournal::default(),
        &pending,
        old.path(),
        new.path(),
    )
    .unwrap();
    // The undo moved one file back, then the app died before its repoint.
    let back = old.path().join("东方").join("东方 2.mp4");
    let at_new = new.path().join("东方").join("东方 2.mp4");
    fs::create_dir_all(back.parent().unwrap()).unwrap();
    fs::rename(&at_new, &back).unwrap();

    pending.repair(&ops, Some(old.path())).unwrap();
    assert!(row_at(&library, &back).is_some());
    assert_rows_match_files(&library, 4);
}

#[test]
fn the_marker_exists_only_while_files_move() {
    let old = tempfile::tempdir().unwrap();
    let new = tempfile::tempdir().unwrap();
    let data = tempfile::tempdir().unwrap();
    let library = library_with_clips(old.path());
    let pending = pending_in(data.path());
    let seen = Cell::new(0);
    let mut ops = Faulty::new(&library, old.path());
    let marker = data.path().join("move-in-progress.json");
    let marker_seen = &seen;
    let marker_path = marker.clone();
    ops.before_move = Box::new(move |_| {
        if marker_path.is_file() {
            marker_seen.set(marker_seen.get() + 1);
        }
    });
    assert!(!pending.move_marked());
    Harness::new(false)
        .run(
            &ops,
            &MoveJournal::default(),
            &pending,
            old.path(),
            new.path(),
            true,
        )
        .unwrap();
    assert_eq!(seen.get(), 4, "marker present during every file move");
    assert!(!marker.exists(), "marker removed after success");

    // Also removed after a failure.
    let mut ops = Faulty::new(&library, new.path());
    let n = new.path().to_path_buf();
    ops.fail_move =
        Box::new(move |log, from, to| is_forward(&n, from, to) && log.forward.len() == 2);
    let other = tempfile::tempdir().unwrap();
    Harness::new(false)
        .run(
            &ops,
            &MoveJournal::default(),
            &pending,
            new.path(),
            other.path(),
            true,
        )
        .unwrap_err();
    assert!(!marker.exists(), "marker removed after a failure");
}

#[test]
fn files_left_in_both_places_are_reported_recorded_and_cleaned_up() {
    use std::os::windows::fs::OpenOptionsExt;
    let old = tempfile::tempdir().unwrap();
    let new = tempfile::tempdir().unwrap();
    let data = tempfile::tempdir().unwrap();
    let library = library_with_clips(old.path());
    let before = library.list_clips().unwrap();
    let pending = pending_in(data.path());
    let mut ops = Faulty::new(&library, old.path());
    let o = old.path().to_path_buf();
    ops.duplicate = Box::new(move |log, from, to| {
        is_forward(&o, from, to) && log.forward.get(1).is_some_and(|f| f == from)
    });
    let h = Harness::new(false);

    let err = h
        .run(
            &ops,
            &MoveJournal::default(),
            &pending,
            old.path(),
            new.path(),
            true,
        )
        .unwrap_err()
        .to_string();

    assert!(err.contains("exist in both places"), "{err}");
    assert!(err.contains("next rescan or start"), "{err}");
    assert!(!err.contains("Every clip is still in the library"), "{err}");
    assert!(
        h.commits.borrow().is_empty(),
        "the move was undone, nothing switched"
    );
    let original = ops.log.borrow().forward[1].clone();
    let copy = new.path().join(original.strip_prefix(old.path()).unwrap());
    assert!(original.is_file() && copy.is_file());
    assert_eq!(pending.entries().unwrap(), vec![stray(&copy, &original)]);
    assert_eq!(
        library.list_clips().unwrap(),
        before,
        "rows on the originals"
    );

    // While the copy cannot be deleted, rescans add no duplicate row.
    let lock = fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(&copy)
        .unwrap();
    for dir in [old.path(), new.path()] {
        let err = rescan_with_repairs(&library, &pending, &ops, dir, no_probe)
            .unwrap_err()
            .to_string();
        assert!(err.contains(&copy.display().to_string()), "{err}");
        assert!(
            err.contains("an extra copy that could not be removed"),
            "{err}"
        );
        assert!(!err.contains("waiting to be matched"), "{err}");
        assert_eq!(library.list_clips().unwrap().len(), 4);
        assert!(row_at(&library, &copy).is_none());
    }
    drop(lock);
    rescan_with_repairs(&library, &pending, &ops, old.path(), no_probe).unwrap();
    assert!(!copy.exists(), "the copy is cleaned up once deletable");
    assert!(original.is_file());
    assert!(pending.entries().unwrap().is_empty());
    assert_eq!(library.list_clips().unwrap(), before);
}

#[test]
fn the_undo_message_says_where_stuck_files_are() {
    let old = tempfile::tempdir().unwrap();
    let new = tempfile::tempdir().unwrap();
    let data = tempfile::tempdir().unwrap();
    let library = library_with_clips(old.path());
    let pending = pending_in(data.path());
    let mut ops = Faulty::new(&library, old.path());
    let (o1, o2) = (old.path().to_path_buf(), old.path().to_path_buf());
    // Undoing the second file: it moves back, its repoint back fails, and so does moving
    // it forward again. It ends up in the old folder.
    ops.fail_move = Box::new(move |log, from, to| {
        is_forward(&o1, from, to)
            && log.forward.get(1).is_some_and(|f| f == from)
            && log.attempts(from, to) >= 1
    });
    ops.fail_repoint = Box::new(move |log, _from, to| {
        to.starts_with(&o2) && log.forward.get(1).is_some_and(|f| f == to)
    });
    let h = Harness::new(true);

    let err = h
        .run(
            &ops,
            &MoveJournal::default(),
            &pending,
            old.path(),
            new.path(),
            true,
        )
        .unwrap_err()
        .to_string();

    assert!(err.contains("disk full"), "{err}");
    assert!(
        err.contains(&format!("still {}", old.path().display())),
        "{err}"
    );
    assert!(err.contains("1 clips could not be matched"), "{err}");
    assert!(!err.contains("remain in"), "{err}");
    assert_eq!(
        files_under(old.path()),
        4,
        "every file is back in the old folder"
    );
    assert_eq!(pending.entries().unwrap().len(), 1);
}

#[test]
fn an_unrecordable_stuck_clip_is_named_and_not_promised_a_fix() {
    let old = tempfile::tempdir().unwrap();
    let new = tempfile::tempdir().unwrap();
    let data = tempfile::tempdir().unwrap();
    let library = library_with_clips(old.path());
    // The pending file cannot be written: its folder would be inside a file.
    fs::write(data.path().join("blocker"), b"x").unwrap();
    let pending = PendingRepoints::new(
        data.path().join("blocker").join("pending-repoints.json"),
        data.path().join("move-in-progress.json"),
    );
    let mut ops = Faulty::new(&library, old.path());
    make_second_stuck(&mut ops, old.path());

    let err = Harness::new(false)
        .run(
            &ops,
            &MoveJournal::default(),
            &pending,
            old.path(),
            new.path(),
            true,
        )
        .unwrap_err()
        .to_string();

    let stuck = ops.log.borrow().forward[1].clone();
    let file = new.path().join(stuck.strip_prefix(old.path()).unwrap());
    assert!(
        err.contains("may show up as new clips without their names and tags"),
        "{err}"
    );
    assert!(err.contains(&file.display().to_string()), "{err}");
    assert!(!err.contains("will fix"), "{err}");
}

#[test]
fn a_repair_blocked_by_an_existing_row_gives_way_to_that_row() {
    // Both files exist: both rows are healthy, so the entry is dropped.
    let data = tempfile::tempdir().unwrap();
    let library = library_with_clips(data.path());
    let ops = LibraryMoves(&library);
    let pending = pending_in(data.path());
    let stale = data.path().join("Lantern Deep").join("Lantern Deep 1.mp4");
    let holder = data.path().join("Lantern Deep").join("Lantern Deep 2.mp4");
    let entry = PendingRepoint {
        file: holder.clone(),
        row: stale.clone(),
        stray_copy: false,
    };
    pending.add(entry.clone()).unwrap();
    assert_eq!(pending.apply(&ops).unwrap(), 0);
    assert!(pending.entries().unwrap().is_empty());
    assert!(row_at(&library, &holder).is_some());
    assert!(row_at(&library, &stale).is_some());
    assert_rows_match_files(&library, 4);

    // The stale row's file is gone: the entry is dropped too; the stale row is then an
    // ordinary row with a missing file.
    pending.add(entry).unwrap();
    fs::remove_file(&stale).unwrap();
    assert_eq!(pending.apply(&ops).unwrap(), 0);
    assert!(pending.entries().unwrap().is_empty());
    assert!(row_at(&library, &holder).is_some());
}

#[test]
fn deleting_a_stuck_clip_deletes_its_real_file_and_entry() {
    let old = tempfile::tempdir().unwrap();
    let new = tempfile::tempdir().unwrap();
    let data = tempfile::tempdir().unwrap();
    let library = library_with_clips(old.path());
    let pending = pending_in(data.path());
    let mut ops = Faulty::new(&library, old.path());
    make_second_stuck(&mut ops, old.path());
    move_game_folders(
        &ops,
        &MoveJournal::default(),
        &pending,
        old.path(),
        new.path(),
    )
    .unwrap_err();
    let row = ops.log.borrow().forward[1].clone();
    let file = new.path().join(row.strip_prefix(old.path()).unwrap());
    let id = row_at(&library, &row).unwrap().id;

    let recycled = RefCell::new(Vec::new());
    delete_clip(&library, &pending, id, |p| {
        recycled.borrow_mut().push(p.to_path_buf());
        fs::remove_file(p).map_err(AppError::from)
    })
    .unwrap();

    assert_eq!(*recycled.borrow(), vec![file.clone()]);
    assert!(!file.exists());
    assert!(pending.entries().unwrap().is_empty());
    ops.lift();
    rescan_with_repairs(&library, &pending, &ops, new.path(), no_probe).unwrap();
    assert_eq!(
        library.list_clips().unwrap().len(),
        3,
        "the clip does not come back"
    );
}

// ---- round 4 ----

fn set_read_only(path: &Path, read_only: bool) {
    let mut permissions = fs::metadata(path).unwrap().permissions();
    #[allow(clippy::permissions_set_readonly_false)]
    permissions.set_readonly(read_only);
    fs::set_permissions(path, permissions).unwrap();
}

fn is_read_only(path: &Path) -> bool {
    fs::metadata(path).unwrap().permissions().readonly()
}

#[test]
fn a_read_only_clip_moved_to_another_drive_ends_only_at_the_destination() {
    let old = tempfile::tempdir().unwrap();
    let new = tempfile::tempdir().unwrap();
    let data = tempfile::tempdir().unwrap();
    let library = library_with_clips(old.path());
    let source = old.path().join("Lantern Deep").join("Lantern Deep 1.mp4");
    let id = row_at(&library, &source).unwrap().id;
    set_read_only(&source, true);
    let pending = pending_in(data.path());
    let mut ops = Faulty::new(&library, old.path());
    ops.copy_only = true;

    let moved = move_game_folders(
        &ops,
        &MoveJournal::default(),
        &pending,
        old.path(),
        new.path(),
    );

    let destination = new.path().join("Lantern Deep").join("Lantern Deep 1.mp4");
    let ok = moved.is_ok();
    let at_destination = destination.is_file();
    let read_only_kept = at_destination && is_read_only(&destination);
    for p in [&source, &destination] {
        if p.exists() {
            set_read_only(p, false);
        }
    }
    assert!(ok, "{moved:?}");
    assert!(!source.exists(), "the source is gone");
    assert!(at_destination);
    assert!(
        read_only_kept,
        "the moved clip keeps its read-only attribute"
    );
    assert_eq!(row_at(&library, &destination).map(|c| c.id), Some(id));
    assert!(pending.entries().unwrap().is_empty());
    assert_rows_match_files(&library, 4);
}

#[test]
fn a_read_only_stray_copy_is_removed_by_the_repair() {
    let data = tempfile::tempdir().unwrap();
    let original = clip_file(data.path(), "Old", "x.mp4");
    let copy = clip_file(data.path(), "New", "x.mp4");
    set_read_only(&copy, true);
    let library = Library::open_in_memory().unwrap();
    let pending = pending_in(data.path());
    pending.add(stray(&copy, &original)).unwrap();

    let left = pending.apply(&LibraryMoves(&library)).unwrap();
    if copy.exists() {
        set_read_only(&copy, false);
    }
    assert_eq!(left, 0);
    assert!(!copy.exists());
    assert!(original.is_file());
    assert!(pending.entries().unwrap().is_empty());
}

#[test]
fn the_repair_error_names_the_files_and_says_what_is_wrong_with_each() {
    use std::os::windows::fs::OpenOptionsExt;
    let old = tempfile::tempdir().unwrap();
    let new = tempfile::tempdir().unwrap();
    let data = tempfile::tempdir().unwrap();
    let library = Library::open_in_memory().unwrap();
    let pending = pending_in(data.path());
    let mut ops = Faulty::new(&library, old.path());
    ops.fail_repoint = Box::new(|_, _, _| true);

    // A stray copy that cannot be deleted while it is held open.
    let original = clip_file(old.path(), "G", "original.mp4");
    let copy = clip_file(new.path(), "G", "original.mp4");
    pending.add(stray(&copy, &original)).unwrap();
    let lock = fs::OpenOptions::new()
        .read(true)
        .share_mode(0)
        .open(&copy)
        .unwrap();

    // Only the stray copy: never described as waiting to be matched.
    let err = rescan_with_repairs(&library, &pending, &ops, old.path(), no_probe)
        .unwrap_err()
        .to_string();
    assert!(err.contains(&copy.display().to_string()), "{err}");
    assert!(
        err.contains("an extra copy that could not be removed"),
        "{err}"
    );
    assert!(err.contains("delete"), "{err}");
    assert!(!err.contains("waiting to be matched"), "{err}");

    // Six stuck clips more: five files are named, then "and 2 more".
    let stuck: Vec<PathBuf> = (1..=6)
        .map(|i| clip_file(new.path(), "G", &format!("stuck {i}.mp4")))
        .collect();
    for file in &stuck {
        pending
            .add(PendingRepoint {
                file: file.clone(),
                row: old.path().join("G").join(file.file_name().unwrap()),
                stray_copy: false,
            })
            .unwrap();
    }
    let h = Harness::new(false);
    let err = h
        .run(
            &ops,
            &MoveJournal::default(),
            &pending,
            old.path(),
            new.path(),
            true,
        )
        .unwrap_err()
        .to_string();
    drop(lock);
    assert!(err.contains("cannot be changed yet"), "{err}");
    assert!(err.contains(&copy.display().to_string()), "{err}");
    assert!(
        err.contains("an extra copy that could not be removed"),
        "{err}"
    );
    for file in &stuck[..4] {
        assert!(err.contains(&file.display().to_string()), "{err}");
    }
    for file in &stuck[4..] {
        assert!(!err.contains(&file.display().to_string()), "{err}");
    }
    assert!(
        err.contains("waiting to be matched to its library entry"),
        "{err}"
    );
    assert!(err.contains("and 2 more"), "{err}");
    assert!(h.commits.borrow().is_empty());
}

#[test]
fn deleting_a_stale_clip_never_recycles_a_file_another_clip_holds() {
    let data = tempfile::tempdir().unwrap();
    let library = library_with_clips(data.path());
    let pending = pending_in(data.path());
    let stale = data.path().join("Lantern Deep").join("Lantern Deep 1.mp4");
    let holder = data.path().join("Lantern Deep").join("Lantern Deep 2.mp4");
    // The stale row's file is missing, so deleting it touches no real Recycle Bin.
    fs::remove_file(&stale).unwrap();
    pending
        .add(PendingRepoint {
            file: holder.clone(),
            row: stale.clone(),
            stray_copy: false,
        })
        .unwrap();
    let id = row_at(&library, &stale).unwrap().id;

    let recycled = RefCell::new(Vec::new());
    delete_clip(&library, &pending, id, |p| {
        recycled.borrow_mut().push(p.to_path_buf());
        fs::remove_file(p).map_err(AppError::from)
    })
    .unwrap();

    assert!(recycled.borrow().is_empty(), "{:?}", recycled.borrow());
    assert!(holder.is_file(), "the other clip's file is kept");
    assert!(row_at(&library, &holder).is_some());
    assert!(row_at(&library, &stale).is_none());
    assert!(pending.entries().unwrap().is_empty());
}

#[test]
fn a_marker_that_does_not_mention_the_clips_folder_is_ignored_and_removed() {
    let old = tempfile::tempdir().unwrap();
    let new = tempfile::tempdir().unwrap();
    let elsewhere = tempfile::tempdir().unwrap();
    let data = tempfile::tempdir().unwrap();
    let library = library_with_clips(old.path());
    let pending = pending_in(data.path());
    let row = old.path().join("Lantern Deep").join("Lantern Deep 1.mp4");
    pending.begin_move(old.path(), new.path()).unwrap();
    let moved_to = new.path().join("Lantern Deep").join("Lantern Deep 1.mp4");
    fs::create_dir_all(moved_to.parent().unwrap()).unwrap();
    fs::rename(&row, &moved_to).unwrap();

    // The clips folder is neither of the marker's folders: the marker is stale.
    pending
        .repair(&LibraryMoves(&library), Some(elsewhere.path()))
        .unwrap();

    assert!(!pending.move_marked(), "marker removed");
    assert!(row_at(&library, &row).is_some(), "not reconciled");
    assert!(row_at(&library, &moved_to).is_none());
}
