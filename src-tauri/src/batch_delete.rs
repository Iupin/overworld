//! Deleting several clips or screenshots at once from the app (the library's selection, a
//! game's "Delete all"): which are refused and why, the normalisation holds, and the
//! scan/move gate.
//! The clips' other users (the loudness queue, the Editor) come through [`ClipUsers`], and
//! the delete itself is supplied, so the rules are tested without the app or the Recycle Bin.

use crate::error::{AppError, Result};
use crate::library::Library;
use crate::types::{Clip, ClipDeleteOutcome, DeleteSkipReason, GameDeleteResult, Screenshot, ScreenshotDeleteOutcome};

/// Why a batch is refused while the app is starting: until the loudness queue exists nobody
/// can tell which clip is open in the player or the Editor.
pub const STARTING_MESSAGE: &str = "the app is still starting; try again in a moment";

/// What else has the clips: the clip open in the player or the Editor, the one being
/// exported, the one being normalised, and the holds that keep normalisation away.
pub trait ClipUsers {
    /// Keeps a clip from being normalised until dropped.
    type Hold;
    fn is_exporting(&self, clip_id: i64) -> bool;
    fn is_open(&self, clip_id: i64) -> bool;
    /// The clip being normalised right now.
    fn running_clip(&self) -> Option<i64>;
    fn hold(&self, clip_id: i64) -> Self::Hold;
}

/// What a batch may delete besides the single-delete rules.
#[derive(Debug, Clone, Copy, Default)]
pub struct BatchRules<'a> {
    /// Favourites are kept (skipped as `Favourite`), decided on the clip as it is when the
    /// batch reaches it.
    pub keep_favourites: bool,
    /// Only clips of this game are deleted; any other is skipped as `NotFound`.
    pub game_id: Option<&'a str>,
}

/// Why `clip` is not deleted, or `None` to delete it. `normalising`: the clip being
/// normalised when the batch began.
pub fn refusal(
    users: &impl ClipUsers,
    normalising: Option<i64>,
    rules: BatchRules,
    clip: &Clip,
) -> Option<DeleteSkipReason> {
    if rules.game_id.is_some_and(|game| game != clip.game_id) {
        Some(DeleteSkipReason::NotFound)
    } else if rules.keep_favourites && clip.favourite {
        Some(DeleteSkipReason::Favourite)
    } else if users.is_exporting(clip.id) {
        Some(DeleteSkipReason::Exporting)
    } else if users.is_open(clip.id) {
        Some(DeleteSkipReason::Open)
    } else if normalising == Some(clip.id) {
        Some(DeleteSkipReason::Normalising)
    } else {
        None
    }
}

/// Deletes the clips `ids` (each once, in order; see [`Library::delete_clips_by`]) by the
/// single-delete rules and `rules`. Every clip but the one being normalised is held from
/// normalisation before the gate is entered (`enter`: the scan/move gate; its error, a
/// clips-folder move, refuses the whole batch and deletes nothing). `users` is `None` while
/// the app is starting: refused, nothing deleted.
pub fn delete_batch<U: ClipUsers, G>(
    library: &Library,
    users: Option<&U>,
    ids: &[i64],
    rules: BatchRules,
    enter: impl FnOnce() -> Result<G>,
    delete: impl FnMut(i64) -> Result<()>,
) -> Result<Vec<ClipDeleteOutcome>> {
    delete_batch_then(library, users, ids, rules, enter, delete, || ()).map(|(outcomes, ())| outcomes)
}

/// [`delete_batch`], then `then` with the gate still held.
fn delete_batch_then<U: ClipUsers, G, T>(
    library: &Library,
    users: Option<&U>,
    ids: &[i64],
    rules: BatchRules,
    enter: impl FnOnce() -> Result<G>,
    delete: impl FnMut(i64) -> Result<()>,
    then: impl FnOnce() -> T,
) -> Result<(Vec<ClipDeleteOutcome>, T)> {
    let users = users.ok_or_else(|| AppError::InvalidInput(STARTING_MESSAGE.into()))?;
    // Read before the holds below, which would stop it.
    let normalising = users.running_clip();
    // Queued normalisations of the others do not start meanwhile (as for a single delete, the
    // holds are taken before the gate; one that started since is stopped).
    let _held: Vec<U::Hold> = ids
        .iter()
        .filter(|&&id| normalising != Some(id))
        .map(|&id| users.hold(id))
        .collect();
    let _gate = enter()?;
    let outcomes = library.delete_clips_by(ids, |clip| refusal(users, normalising, rules, clip), delete);
    Ok((outcomes, then()))
}

/// Why screenshot `shot` is not deleted by a batch with `rules`, or `None` to delete it.
pub fn screenshot_refusal(rules: BatchRules, shot: &Screenshot) -> Option<DeleteSkipReason> {
    if rules.game_id.is_some_and(|game| game != shot.game_id) {
        Some(DeleteSkipReason::NotFound)
    } else if rules.keep_favourites && shot.favourite {
        Some(DeleteSkipReason::Favourite)
    } else {
        None
    }
}

/// Deletes the screenshots `ids` (each once, in order; see [`Library::delete_screenshots_by`])
/// by `rules`, inside the scan/move gate (`enter`; its error refuses the whole batch).
pub fn delete_screenshot_batch<G>(
    library: &Library,
    ids: &[i64],
    rules: BatchRules,
    enter: impl FnOnce() -> Result<G>,
    delete: impl FnMut(i64) -> Result<()>,
) -> Result<Vec<ScreenshotDeleteOutcome>> {
    let _gate = enter()?;
    Ok(library.delete_screenshots_by(ids, |shot| screenshot_refusal(rules, shot), delete))
}

/// A game's "Delete all": the clips `clip_ids` as [`delete_batch`] deletes them, then the
/// screenshots `shot_ids`, both only while still of game `game_id` (others are `NotFound`) and
/// never a favourite (decided here, on the item as it is when the batch reaches it), all in
/// one pass through the gate. `shot_ids` `None` (asked by a UI that does not know
/// screenshots): no screenshot is touched and the result is the clips' list as before.
#[allow(clippy::too_many_arguments)]
pub fn delete_game_items<U: ClipUsers, G>(
    library: &Library,
    users: Option<&U>,
    game_id: &str,
    clip_ids: &[i64],
    shot_ids: Option<&[i64]>,
    enter: impl FnOnce() -> Result<G>,
    delete_clip: impl FnMut(i64) -> Result<()>,
    delete_shot: impl FnMut(i64) -> Result<()>,
) -> Result<GameDeleteResult> {
    let rules = BatchRules { keep_favourites: true, game_id: Some(game_id) };
    let (clips, screenshots) = delete_batch_then(library, users, clip_ids, rules, enter, delete_clip, || {
        shot_ids.map(|ids| library.delete_screenshots_by(ids, |shot| screenshot_refusal(rules, shot), delete_shot))
    })?;
    Ok(match screenshots {
        None => GameDeleteResult::Clips(clips),
        Some(screenshots) => GameDeleteResult::Both { clips, screenshots },
    })
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::collections::HashSet;
    use std::fs;
    use std::path::Path;
    use std::rc::Rc;
    use std::sync::atomic::AtomicBool;
    use std::sync::Mutex;

    use super::*;
    use crate::clips_move::{self, PendingRepoints};
    use crate::library::NewClip;

    /// The clips' other users, as the test sets them; `log` records holds, releases and the gate.
    #[derive(Default)]
    struct Users {
        exporting: HashSet<i64>,
        open: Option<i64>,
        running: Option<i64>,
        held: Rc<RefCell<HashSet<i64>>>,
        log: Rc<RefCell<Vec<String>>>,
    }

    struct Hold {
        id: i64,
        held: Rc<RefCell<HashSet<i64>>>,
        log: Rc<RefCell<Vec<String>>>,
    }

    impl Drop for Hold {
        fn drop(&mut self) {
            self.held.borrow_mut().remove(&self.id);
            self.log.borrow_mut().push(format!("release {}", self.id));
        }
    }

    impl ClipUsers for Users {
        type Hold = Hold;
        fn is_exporting(&self, clip_id: i64) -> bool {
            self.exporting.contains(&clip_id)
        }
        fn is_open(&self, clip_id: i64) -> bool {
            self.open == Some(clip_id)
        }
        fn running_clip(&self) -> Option<i64> {
            self.running
        }
        fn hold(&self, clip_id: i64) -> Hold {
            self.held.borrow_mut().insert(clip_id);
            self.log.borrow_mut().push(format!("hold {clip_id}"));
            Hold { id: clip_id, held: self.held.clone(), log: self.log.clone() }
        }
    }

    /// Creates `<dir>\<game>\<stem>.mp4` and a clip of the (invented) `game` pointing at it.
    fn clip_of(dir: &Path, game: &str, stem: &str) -> NewClip {
        let folder = dir.join(game);
        fs::create_dir_all(&folder).unwrap();
        let path = folder.join(format!("{stem}.mp4"));
        fs::write(&path, b"video").unwrap();
        NewClip {
            path,
            game_id: format!("test:{}", game.to_lowercase().replace(' ', "-")),
            game_name: game.into(),
            name: stem.into(),
            created_at: 1,
            duration_ms: 1000,
            size_bytes: 5,
            thumbnail_path: None,
            tracks: vec![],
        }
    }

    fn pending_in(dir: &Path) -> PendingRepoints {
        PendingRepoints::new(dir.join("pending-repoints.json"), dir.join("move-in-progress.json"))
    }

    /// The test's stand-in for the Recycle Bin: the file is removed.
    fn remove(path: &Path) -> Result<()> {
        fs::remove_file(path)?;
        Ok(())
    }

    fn deleted(id: i64) -> ClipDeleteOutcome {
        ClipDeleteOutcome { clip_id: id, deleted: true, reason: None, detail: None }
    }

    fn skipped(id: i64, reason: DeleteSkipReason) -> ClipDeleteOutcome {
        ClipDeleteOutcome { clip_id: id, deleted: false, reason: Some(reason), detail: None }
    }

    /// A gate that is free.
    fn free() -> Result<()> {
        Ok(())
    }

    #[test]
    fn the_open_exporting_and_normalising_clips_are_refused_and_left_whole() {
        let dir = tempfile::tempdir().unwrap();
        let lib = Library::open_in_memory().unwrap();
        let pending = pending_in(dir.path());
        let open = lib.add_clip(clip_of(dir.path(), "Ember Run", "open")).unwrap();
        let exporting = lib.add_clip(clip_of(dir.path(), "Ember Run", "exporting")).unwrap();
        let normalising = lib.add_clip(clip_of(dir.path(), "Ember Run", "normalising")).unwrap();
        let free_clip = lib.add_clip(clip_of(dir.path(), "Ember Run", "free")).unwrap();
        let users = Users {
            exporting: HashSet::from([exporting.id]),
            open: Some(open.id),
            running: Some(normalising.id),
            ..Users::default()
        };
        let outcomes = delete_batch(
            &lib,
            Some(&users),
            &[open.id, exporting.id, normalising.id, free_clip.id],
            BatchRules::default(),
            free,
            |id| clips_move::delete_clip(&lib, &pending, id, remove),
        )
        .unwrap();
        assert_eq!(
            outcomes,
            vec![
                skipped(open.id, DeleteSkipReason::Open),
                skipped(exporting.id, DeleteSkipReason::Exporting),
                skipped(normalising.id, DeleteSkipReason::Normalising),
                deleted(free_clip.id),
            ]
        );
        for kept in [&open, &exporting, &normalising] {
            assert!(kept.path.exists(), "{} keeps its file", kept.name);
            assert!(lib.get(kept.id).is_ok(), "{} keeps its row", kept.name);
        }
        assert!(!free_clip.path.exists());
    }

    #[test]
    fn the_others_are_held_from_normalisation_before_the_gate_until_the_batch_ends() {
        let dir = tempfile::tempdir().unwrap();
        let lib = Library::open_in_memory().unwrap();
        let pending = pending_in(dir.path());
        let a = lib.add_clip(clip_of(dir.path(), "Ember Run", "a")).unwrap();
        let running = lib.add_clip(clip_of(dir.path(), "Ember Run", "running")).unwrap();
        let b = lib.add_clip(clip_of(dir.path(), "Ember Run", "b")).unwrap();
        let users = Users { running: Some(running.id), ..Users::default() };
        let log = users.log.clone();
        let held = users.held.clone();
        let outcomes = delete_batch(
            &lib,
            Some(&users),
            &[a.id, running.id, b.id],
            BatchRules::default(),
            || {
                log.borrow_mut().push("gate".into());
                Ok(())
            },
            |id| {
                assert!(held.borrow().contains(&id), "clip {id} is held while it is deleted");
                clips_move::delete_clip(&lib, &pending, id, remove)
            },
        )
        .unwrap();
        assert_eq!(outcomes[1], skipped(running.id, DeleteSkipReason::Normalising));
        let log = log.borrow();
        // The running clip is refused, not held (a hold would stop its job).
        assert_eq!(&log[..3], [format!("hold {}", a.id), format!("hold {}", b.id), "gate".to_string()]);
        assert!(held.borrow().is_empty(), "every hold is released when the batch ends");
    }

    #[test]
    fn a_clips_folder_move_refuses_the_whole_batch_and_deletes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let lib = Library::open_in_memory().unwrap();
        let a = lib.add_clip(clip_of(dir.path(), "Ember Run", "a")).unwrap();
        let users = Users::default();
        let gate = Mutex::new(());
        let moving = AtomicBool::new(true);
        let _move_runs = gate.lock().unwrap();
        let result = delete_batch(
            &lib,
            Some(&users),
            &[a.id],
            BatchRules::default(),
            || crate::app::no_scans_or_moves(&gate, &moving),
            |_| panic!("nothing is deleted during a move"),
        );
        let err = result.expect_err("refused");
        assert!(err.message().contains("being moved"), "{err}");
        assert!(a.path.exists() && lib.get(a.id).is_ok());
        assert!(users.held.borrow().is_empty(), "the holds are released");
    }

    #[test]
    fn nothing_is_deleted_while_the_app_is_starting() {
        let dir = tempfile::tempdir().unwrap();
        let lib = Library::open_in_memory().unwrap();
        let a = lib.add_clip(clip_of(dir.path(), "Ember Run", "a")).unwrap();
        // No loudness queue yet: the clip open in the player cannot be known.
        let result = delete_batch::<Users, ()>(&lib, None, &[a.id], BatchRules::default(), free, |_| {
            panic!("nothing is deleted while starting")
        });
        let err = result.expect_err("refused");
        assert!(err.message().contains(STARTING_MESSAGE), "{err}");
        assert!(a.path.exists() && lib.get(a.id).is_ok());
    }

    #[test]
    fn a_favourite_is_kept_whatever_the_caller_believed() {
        let dir = tempfile::tempdir().unwrap();
        let lib = Library::open_in_memory().unwrap();
        let pending = pending_in(dir.path());
        let a = lib.add_clip(clip_of(dir.path(), "Ember Run", "a")).unwrap();
        let b = lib.add_clip(clip_of(dir.path(), "Ember Run", "b")).unwrap();
        // The dialog counted both as not favourites; then b was starred.
        lib.set_favourite(b.id, true).unwrap();
        let rules = BatchRules { keep_favourites: true, game_id: Some("test:ember-run") };
        let outcomes = delete_batch(&lib, Some(&Users::default()), &[a.id, b.id], rules, free, |id| {
            clips_move::delete_clip(&lib, &pending, id, remove)
        })
        .unwrap();
        assert_eq!(outcomes, vec![deleted(a.id), skipped(b.id, DeleteSkipReason::Favourite)]);
        assert!(b.path.exists() && lib.get(b.id).unwrap().favourite);
    }

    #[test]
    fn without_keep_favourites_a_favourite_is_deleted() {
        let dir = tempfile::tempdir().unwrap();
        let lib = Library::open_in_memory().unwrap();
        let pending = pending_in(dir.path());
        let a = lib.add_clip(clip_of(dir.path(), "Ember Run", "a")).unwrap();
        lib.set_favourite(a.id, true).unwrap();
        let outcomes = delete_batch(&lib, Some(&Users::default()), &[a.id], BatchRules::default(), free, |id| {
            clips_move::delete_clip(&lib, &pending, id, remove)
        })
        .unwrap();
        assert_eq!(outcomes, vec![deleted(a.id)]);
    }

    /// Writes `<dir>\<game>\Screenshots\<stem>.png` and adds it as a screenshot of `game`.
    fn shot_of(lib: &Library, dir: &Path, game: &str, stem: &str) -> crate::types::Screenshot {
        let folder = dir.join(game).join("Screenshots");
        fs::create_dir_all(&folder).unwrap();
        let path = folder.join(format!("{stem}.png"));
        fs::write(&path, b"png").unwrap();
        lib.add_screenshot(crate::library::NewScreenshot {
            path,
            game_id: format!("test:{}", game.to_lowercase().replace(' ', "-")),
            game_name: game.into(),
            created_at: 1,
            size_bytes: 3,
            width: 0,
            height: 0,
        })
        .unwrap()
    }

    fn shot_deleted(id: i64) -> ScreenshotDeleteOutcome {
        ScreenshotDeleteOutcome { screenshot_id: id, deleted: true, reason: None, detail: None }
    }

    fn shot_skipped(id: i64, reason: DeleteSkipReason) -> ScreenshotDeleteOutcome {
        ScreenshotDeleteOutcome { screenshot_id: id, deleted: false, reason: Some(reason), detail: None }
    }

    #[test]
    fn a_game_s_delete_all_takes_its_clips_and_screenshots_but_no_favourite_and_nothing_of_another_game() {
        let dir = tempfile::tempdir().unwrap();
        let lib = Library::open_in_memory().unwrap();
        let pending = pending_in(dir.path());
        let clip = lib.add_clip(clip_of(dir.path(), "Ember Run", "clip")).unwrap();
        let star_clip = lib.add_clip(clip_of(dir.path(), "Ember Run", "star")).unwrap();
        lib.set_favourite(star_clip.id, true).unwrap();
        let other_clip = lib.add_clip(clip_of(dir.path(), "Tin Comet", "other")).unwrap();
        let shot = shot_of(&lib, dir.path(), "Ember Run", "shot");
        let star_shot = shot_of(&lib, dir.path(), "Ember Run", "star shot");
        // Starred after the dialog counted it.
        lib.set_screenshot_favourite(star_shot.id, true).unwrap();
        let other_shot = shot_of(&lib, dir.path(), "Tin Comet", "other shot");
        let log = Rc::new(RefCell::new(Vec::<String>::new()));
        let result = delete_game_items(
            &lib,
            Some(&Users::default()),
            "test:ember-run",
            &[clip.id, star_clip.id, other_clip.id],
            Some(&[shot.id, star_shot.id, other_shot.id, 999]),
            || {
                log.borrow_mut().push("gate".into());
                Ok(())
            },
            |id| {
                log.borrow_mut().push(format!("clip {id}"));
                clips_move::delete_clip(&lib, &pending, id, remove)
            },
            |id| {
                log.borrow_mut().push(format!("shot {id}"));
                clips_move::delete_screenshot(&lib, &pending, id, remove)
            },
        )
        .unwrap();
        assert_eq!(
            result,
            GameDeleteResult::Both {
                clips: vec![
                    deleted(clip.id),
                    skipped(star_clip.id, DeleteSkipReason::Favourite),
                    skipped(other_clip.id, DeleteSkipReason::NotFound),
                ],
                screenshots: vec![
                    shot_deleted(shot.id),
                    shot_skipped(star_shot.id, DeleteSkipReason::Favourite),
                    shot_skipped(other_shot.id, DeleteSkipReason::NotFound),
                    shot_skipped(999, DeleteSkipReason::NotFound),
                ],
            }
        );
        assert_eq!(*log.borrow(), ["gate".to_string(), format!("clip {}", clip.id), format!("shot {}", shot.id)], "one pass through the gate");
        assert!(!clip.path.exists() && !shot.path.exists());
        for kept in [&star_shot.path, &other_shot.path, &star_clip.path, &other_clip.path] {
            assert!(kept.exists());
        }
        let mut left: Vec<String> = lib.list_screenshots().unwrap().into_iter().map(|s| s.name).collect();
        left.sort();
        assert_eq!(left, ["other shot", "star shot"]);
    }

    #[test]
    fn a_game_s_delete_all_asked_without_screenshot_ids_touches_no_screenshot() {
        let dir = tempfile::tempdir().unwrap();
        let lib = Library::open_in_memory().unwrap();
        let pending = pending_in(dir.path());
        let clip = lib.add_clip(clip_of(dir.path(), "Ember Run", "clip")).unwrap();
        let shot = shot_of(&lib, dir.path(), "Ember Run", "shot");
        let result = delete_game_items(
            &lib,
            Some(&Users::default()),
            "test:ember-run",
            &[clip.id],
            None,
            free,
            |id| clips_move::delete_clip(&lib, &pending, id, remove),
            |_| panic!("no screenshot is deleted"),
        )
        .unwrap();
        assert_eq!(result, GameDeleteResult::Clips(vec![deleted(clip.id)]));
        assert!(shot.path.exists() && lib.get_screenshot(shot.id).is_ok());
    }

    #[test]
    fn a_clips_folder_move_refuses_a_screenshot_batch_and_deletes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let lib = Library::open_in_memory().unwrap();
        let shot = shot_of(&lib, dir.path(), "Ember Run", "shot");
        let gate = Mutex::new(());
        let moving = AtomicBool::new(true);
        let _move_runs = gate.lock().unwrap();
        let err = delete_screenshot_batch(
            &lib,
            &[shot.id],
            BatchRules::default(),
            || crate::app::no_scans_or_moves(&gate, &moving),
            |_| panic!("nothing is deleted during a move"),
        )
        .expect_err("refused");
        assert!(err.message().contains("being moved"), "{err}");
        assert!(shot.path.exists() && lib.get_screenshot(shot.id).is_ok());
    }

    #[test]
    fn a_selection_of_screenshots_deletes_favourites_too() {
        let dir = tempfile::tempdir().unwrap();
        let lib = Library::open_in_memory().unwrap();
        let pending = pending_in(dir.path());
        let a = shot_of(&lib, dir.path(), "Ember Run", "a");
        lib.set_screenshot_favourite(a.id, true).unwrap();
        let b = shot_of(&lib, dir.path(), "Tin Comet", "b");
        let outcomes = delete_screenshot_batch(&lib, &[a.id, b.id], BatchRules::default(), free, |id| {
            clips_move::delete_screenshot(&lib, &pending, id, remove)
        })
        .unwrap();
        assert_eq!(outcomes, vec![shot_deleted(a.id), shot_deleted(b.id)]);
        assert!(lib.list_screenshots().unwrap().is_empty());
    }

    #[test]
    fn a_game_s_batch_deletes_only_that_game_s_clips() {
        let dir = tempfile::tempdir().unwrap();
        let lib = Library::open_in_memory().unwrap();
        let pending = pending_in(dir.path());
        let ours = lib.add_clip(clip_of(dir.path(), "Ember Run", "ours")).unwrap();
        let other = lib.add_clip(clip_of(dir.path(), "Tin Comet", "other")).unwrap();
        let rules = BatchRules { keep_favourites: true, game_id: Some("test:ember-run") };
        let outcomes = delete_batch(&lib, Some(&Users::default()), &[ours.id, other.id], rules, free, |id| {
            clips_move::delete_clip(&lib, &pending, id, remove)
        })
        .unwrap();
        assert_eq!(outcomes, vec![deleted(ours.id), skipped(other.id, DeleteSkipReason::NotFound)]);
        assert!(other.path.exists() && lib.get(other.id).is_ok());
    }
}
