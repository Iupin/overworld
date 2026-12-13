use super::*;
use crate::library::NewClip;
use crate::types::ClipTrack;
use std::cell::{Cell, RefCell};

const NAMES: [(&str, &str); 4] = [
    ("Hades", "Hades 1.mp4"),
    ("Hades", "Hades 2.mp4"),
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
    PendingRepoints::new(dir.join("pending-repoints.json"))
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
    before_move: Box<dyn Fn(&Path) + 'a>,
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
            before_move: Box::new(|_| {}),
        }
    }

    fn lift(&self) {
        self.lifted.set(true);
    }
}

impl MoveOps for Faulty<'_> {
    fn move_file(&self, from: &Path, to: &Path) -> std::result::Result<(), MoveFileError> {
        (self.before_move)(from);
        let fail = {
            let mut log = self.log.borrow_mut();
            if from.starts_with(&self.old)
                && !to.starts_with(&self.old)
                && !log.forward.iter().any(|f| f == from)
            {
                log.forward.push(from.to_path_buf());
            }
            let fail = !self.lifted.get() && (self.fail_move)(&log, from, to);
            log.moves.push((from.to_path_buf(), to.to_path_buf()));
            fail
        };
        if fail {
            return Err(MoveFileError::Unchanged(AppError::Io(
                std::io::Error::other(format!("injected: cannot move {}", from.display())),
            )));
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

    assert!(new.path().join("Hades").join("Hades 1.mp4").is_file());
    assert!(new.path().join("东方").join("东方 2.mp4").is_file());
    assert!(!old.path().join("Hades").exists(), "emptied folder removed");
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
    clip_file(old.path(), "Hades", "Hades 1.mp4");
    clip_file(new.path(), "Hades", "Hades 2.mp4");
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
    assert!(new.path().join("Hades").join("Hades 1.mp4").is_file());
    assert!(new.path().join("Hades").join("Hades 2.mp4").is_file());

    let old = tempfile::tempdir().unwrap();
    let original = clip_file(old.path(), "Hades", "Hades 2.mp4");
    let err = move_game_folders(
        &LibraryMoves(&library),
        &journal,
        &pending,
        old.path(),
        new.path(),
    )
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
            &pending_in(old.path()),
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

    assert!(matches!(err, MoveError::Unchanged(_)), "{err:?}");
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
        matches!(err, MoveError::Split { unmatched: 0, .. }),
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
            MoveError::Split {
                left: 1,
                unmatched: 0,
                ..
            }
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
        matches!(err, MoveError::Split { unmatched: 1, .. }),
        "{err:?}"
    );

    let stuck_row = ops.log.borrow().forward[1].clone();
    let stuck_file = new.path().join(stuck_row.strip_prefix(old.path()).unwrap());
    assert!(stuck_file.is_file());
    assert!(!stuck_row.exists());
    assert_eq!(
        pending.entries(),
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
        assert!(!rescan_with_repairs(&library, &pending, &ops, dir, no_probe).unwrap());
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
    assert!(pending.entries().is_empty());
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
        matches!(err, MoveError::Split { unmatched: 1, .. }),
        "{err:?}"
    );

    let file_at = ops.log.borrow().forward[1].clone(); // back in the old folder
    let row_on = new.path().join(file_at.strip_prefix(old.path()).unwrap());
    assert!(file_at.is_file());
    assert_eq!(
        pending.entries(),
        vec![PendingRepoint {
            file: file_at.clone(),
            row: row_on.clone(),
            stray_copy: false
        }]
    );
    let before = row_at(&library, &row_on).expect("row kept");
    for dir in [new.path(), old.path()] {
        assert!(!rescan_with_repairs(&library, &pending, &ops, dir, no_probe).unwrap());
        assert_eq!(library.list_clips().unwrap().len(), 4);
    }

    ops.lift();
    rescan_with_repairs(&library, &pending, &ops, old.path(), no_probe).unwrap();
    let repaired = row_at(&library, &file_at).expect("row repaired");
    assert_eq!(repaired.id, before.id);
    assert_eq!(repaired.tags, before.tags);
    assert_eq!(repaired.tracks, before.tracks);
    assert!(pending.entries().is_empty());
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
    assert!(moved.undo(&ops, &journal, &pending).complete());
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
fn recorder_temp_files_are_not_moved() {
    let old = tempfile::tempdir().unwrap();
    let new = tempfile::tempdir().unwrap();
    clip_file(old.path(), "Hades", "Hades 1.mp4");
    let temp = clip_file(old.path(), "Hades", ".overworld-clip-1-0.tmp.mp4");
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
    assert!(new.path().join("Hades").join("Hades 1.mp4").is_file());
}

// ---- journal ----

#[test]
fn journal_resolves_moved_files_for_the_save_flow() {
    let old = tempfile::tempdir().unwrap();
    let new = tempfile::tempdir().unwrap();
    // Saved to disk but not yet in the library when the move runs.
    let saved = clip_file(old.path(), "Hades", "Hades 1.mp4");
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
    assert_eq!(now, new.path().join("Hades").join("Hades 1.mp4"));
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
    assert!(pending.entries().is_empty());

    fs::write(data.path().join("pending-repoints.json"), b"{ not json").unwrap();
    assert!(pending.entries().is_empty());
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
    assert_eq!(pending_in(data.path()).entries(), vec![entry]);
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
    assert_eq!(pending.apply(&LibraryMoves(&library)), 0);
    assert!(!copy.exists());
    assert!(original.is_file());
    assert!(pending.entries().is_empty());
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
    assert_eq!(pending.apply(&LibraryMoves(&library)), 0);
    assert!(pending.entries().is_empty());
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
    assert!(!old.path().join("Hades").exists());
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
        Path::new(r"C:\Clips\Hades"),
        Path::new(r"C:\clips")
    ));
    assert!(!is_within(
        Path::new(r"C:\ClipsOld"),
        Path::new(r"C:\Clips")
    ));
}
